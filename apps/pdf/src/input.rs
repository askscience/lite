//! Pointer and keyboard: what a press, a drag, the wheel and a key do, the
//! menus' and dialogs' answers, and the `debug …` messages headless tests send.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use lite_ui::app::{Cx, Pointer, BTN_LEFT, BTN_MIDDLE, BTN_RIGHT};
use lite_ui::dialog::{DialogEvent, Form};
use lite_ui::field::{self, FieldEvent};
use lite_ui::geom::inflate;
use lite_ui::keys::code;
use lite_ui::menu::{Click, ContextMenu, Entry, Item};
use lite_ui::{i18n, inside, Key, R};
use pdfcraft_render::{DestView, LinkTarget};

use crate::edit::Op;
use crate::view::{self, PanelItem, OUTLINE_ROW, TABS_H};
use crate::{cmd, t, Act, Ask, Choose, Dialog, Drag, FormFor, Hit, MenuFor, Mode, Pane, Pdf, PromptFor, Sel, Side, Zoom, FIND_DELAY, ZOOMS};

const FIELD_TEXT: f32 = 13.5;
/// Two presses this close make a double click.
const DOUBLE: Duration = Duration::from_millis(400);

/// What is under (x, y), the popups aside.
pub fn hit_at(me: &mut Pdf, x: f32, y: f32) -> Option<Hit> {
    if let Some((bar, parts)) = view::sel_bar(me) {
        if inside(bar, x, y) {
            return parts.into_iter().find(|(r, _)| inside(*r, x, y)).map(|(_, a)| Hit::SelAct(a)).or(Some(Hit::Page));
        }
    }
    if let Some((bar, keep, drop)) = view::ink_bar(me) {
        if inside(keep, x, y) {
            return Some(Hit::InkSave);
        }
        if inside(drop, x, y) {
            return Some(Hit::InkDiscard);
        }
        if inside(bar, x, y) {
            return None;
        }
    }
    for (r, k) in me.bar.hits() {
        if inside(r, x, y) {
            return Some(k.map_or(Hit::More, Hit::Act));
        }
    }
    if let Some((_, h)) = me.lay.parts.iter().rev().find(|(r, _)| inside(*r, x, y)) {
        return Some(*h);
    }
    // The top, and the rows under it over the document.
    if me.lay.strip.3 > 0.0 && inside(me.strip.view(), x, y) {
        return me.strip.at(x, y).map(Hit::Thumb);
    }
    if y < view::HEADER || [me.lay.strip, me.lay.find, me.lay.mode].iter().any(|r| inside(*r, x, y)) {
        return None;
    }
    me.doc.as_ref()?;
    let stacked = me.nav.is_stacked();
    let shown = if stacked { me.nav.top() } else { Pane::Doc };
    // The side bar.
    if (shown == Pane::Outline || (!stacked && me.lay.side.2 > 0.0)) && inside(me.lay.side, x, y) {
        if me.side == Side::Pages && !stacked {
            return me.strip.at(x, y).map(Hit::Thumb);
        }
        let s = me.lay.side;
        let top = s.1 + TABS_H + 8.0 - me.outline_scroll.offset();
        if y < s.1 + TABS_H || y < top {
            return None;
        }
        let i = ((y - top) / OUTLINE_ROW) as usize;
        return (i < me.outline_len()).then_some(Hit::Row(i));
    }
    // The Comments panel.
    if (shown == Pane::Comments || (!stacked && me.lay.panel.2 > 0.0)) && inside(me.lay.panel, x, y) {
        return panel_hit(me, x, y);
    }
    if shown == Pane::Doc && inside(me.lay.pages, x, y) {
        return Some(Hit::Page);
    }
    None
}

fn panel_hit(me: &Pdf, x: f32, y: f32) -> Option<Hit> {
    let p = me.lay.panel;
    let area = (p.0 + 1.0, p.1 + TABS_H, p.2 - 1.0, (p.3 - TABS_H).max(0.0));
    if !inside(area, x, y) {
        return None;
    }
    let off = me.panel_scroll.offset();
    let comments = me.doc.as_ref().and_then(|d| d.comments.as_ref());
    for (iy, h, it) in view::panel_items(me, p.2) {
        let r = (area.0 + 12.0, area.1 + iy - off, area.2 - 24.0, h);
        if !inside(r, x, y) {
            continue;
        }
        return match it {
            PanelItem::Mark(i) => {
                let b = (r.0 + r.2 - 6.0 - 32.0, r.1 + 1.0, 32.0, 32.0);
                inside(b, x, y).then_some(Hit::MarkRemove(i))
            }
            PanelItem::Comment(i, _) => {
                let can_edit = comments.and_then(|c| c.get(i)).is_some_and(|c| c.parent.is_none());
                for (b, k) in view::card_buttons(r, can_edit) {
                    if inside(b, x, y) {
                        return Some(match k {
                            0 => Hit::CommentEdit(i),
                            1 => Hit::CommentReply(i),
                            _ => Hit::CommentDelete(i),
                        });
                    }
                }
                Some(Hit::Comment(i))
            }
            _ => None,
        };
    }
    None
}

fn hoverable(h: Hit) -> bool {
    !matches!(h, Hit::Page | Hit::FindField)
}

fn hover(me: &mut Pdf, cx: &mut Cx<Pdf>, h: Option<Hit>) {
    for k in me.fx.hover(h) {
        if let Some(r) = view::rect_of(me, k) {
            cx.mark_area(me.id, inflate(r, 2.0));
        }
    }
}

pub fn pointer(me: &mut Pdf, cx: &mut Cx<Pdf>, ev: Pointer) {
    match ev {
        Pointer::Enter { x, y } | Pointer::Motion { x, y } | Pointer::Press { x, y, .. } | Pointer::Release { x, y, .. } => me.pointer = (x, y),
        _ => {}
    }
    if let Some((fc, _)) = &mut me.chooser {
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
    if me.bar.menu_open() {
        match ev {
            Pointer::Motion { x, y } => {
                let row = me.bar.menu_rows().find(|(r, _)| inside(*r, x, y)).map(|(_, i)| Hit::MoreRow(i as u8));
                me.fx.hover(row);
                cx.mark(me.id);
            }
            Pointer::Press { x, y, .. } => {
                let (page, zoom) = (me.page_label.clone(), me.zoom_label.clone());
                let row = me.bar.menu_rows().find(|(r, _)| inside(*r, x, y)).map(|(_, i)| i);
                let a = {
                    let acts = view::actions(me, &page, &zoom);
                    row.and_then(|i| me.bar.menu_action(&acts, i))
                };
                me.bar.close_menu();
                me.fx.reset();
                cx.mark(me.id);
                if let Some(a) = a {
                    act(me, cx, a);
                }
            }
            Pointer::Scroll { dy } if me.bar.scroll_menu(dy) => cx.mark(me.id),
            _ => {}
        }
        return;
    }
    match ev {
        Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
            if me.drag.is_some() {
                return drag_to(me, cx, x, y);
            }
            let h = hit_at(me, x, y).filter(|h| hoverable(*h));
            hover(me, cx, h);
        }
        Pointer::Leave => hover(me, cx, None),
        Pointer::Release { .. } => release(me, cx),
        Pointer::Scroll { dy } => scroll(me, cx, dy),
        Pointer::Press { button, x, y } => press(me, cx, button, x, y),
    }
}

fn scroll(me: &mut Pdf, cx: &mut Cx<Pdf>, dy: f32) {
    let (x, y) = me.pointer;
    let (ctrl, shift) = cx.modifiers();
    if inside(me.strip.view(), x, y) && me.side_shown() && (me.lay.compact || me.side == Side::Pages) {
        if me.strip.scroll_by(dy) {
            cx.mark_area(me.id, me.strip.view());
            me.want();
        }
        return;
    }
    match hit_at(me, x, y) {
        Some(Hit::Row(_)) | None if inside(me.lay.side, x, y) => {
            if me.outline_scroll.by(dy) {
                cx.mark_area(me.id, me.lay.side);
            }
        }
        Some(Hit::Comment(_) | Hit::CommentEdit(_) | Hit::CommentReply(_) | Hit::CommentDelete(_) | Hit::MarkRemove(_)) => {
            if me.panel_scroll.by(dy) {
                cx.mark_area(me.id, me.lay.panel);
            }
        }
        _ if inside(me.lay.panel, x, y) && (me.lay.panel.2 > 0.0 && !me.nav.is_stacked() || me.nav.top() == Pane::Comments) => {
            if me.panel_scroll.by(dy) {
                cx.mark_area(me.id, me.lay.panel);
            }
        }
        _ if inside(me.lay.pages, x, y) && me.doc.is_some() => {
            if ctrl {
                me.zoom_by(cx, if dy < 0.0 { 1 } else { -1 }, Some((x, y)));
                return;
            }
            let moved = if shift { me.view.scroll_by(dy, 0.0) } else { me.view.scroll_by(0.0, dy) };
            if moved {
                me.sync_page(cx);
                cx.mark_area(me.id, me.lay.pages);
            }
        }
        _ => {}
    }
}

fn press(me: &mut Pdf, cx: &mut Cx<Pdf>, button: u32, x: f32, y: f32) {
    let h = hit_at(me, x, y);
    // Typing goes to the find field only while it is clicked.
    if h != Some(Hit::FindField) && me.find.field.focused {
        me.find.field.focused = false;
        cx.mark_area(me.id, me.lay.find);
    }
    if button == BTN_MIDDLE {
        if h == Some(Hit::Page) {
            me.drag = Some(Drag::Pan { last: (x, y) });
        }
        return;
    }
    if button == BTN_RIGHT {
        match h {
            Some(Hit::Page) => {
                if me.sel.is_some() && sel_contains(me, x, y) {
                    let entries = vec![
                        Entry::Item(Item::new(cmd::COPY, t("plugin.pdf.annot.copy"), "ui/copy")),
                        Entry::Item(Item::new(cmd::HIGHLIGHT, t("plugin.pdf.annot.highlight"), "ui/highlight")),
                    ];
                    open_menu(me, cx, ContextMenu::at(&me.text, entries, x, y, (me.w, me.h)), MenuFor::Selection);
                } else if let Some((page, _, _)) = me.view.at(x, y) {
                    page_menu(me, cx, page, None, (x, y));
                }
            }
            Some(Hit::Thumb(i)) => page_menu(me, cx, i, me.strip.slot(i), (x, y)),
            _ => {}
        }
        return;
    }
    if button != BTN_LEFT {
        return;
    }
    let now = Instant::now();
    let clicks = match me.last_click {
        Some((t, lx, ly, n)) if now.duration_since(t) < DOUBLE && (lx - x).abs() < 6.0 && (ly - y).abs() < 6.0 => n.saturating_add(1),
        _ => 1,
    };
    me.last_click = Some((now, x, y, clicks));
    let Some(h) = h else {
        // The top stands for a title bar: dragging it moves the window.
        if y < view::HEADER {
            cx.begin_move(me.id);
        }
        return;
    };
    match h {
        Hit::Act(a) => act(me, cx, a),
        Hit::More => {
            let (page, zoom) = (me.page_label.clone(), me.zoom_label.clone());
            let acts = view::actions(me, &page, &zoom);
            me.bar.toggle_menu(&me.text, &acts, (me.w, me.h));
            me.fx.reset();
            cx.mark(me.id);
        }
        Hit::MoreRow(_) => {}
        Hit::DocMenu => doc_menu(me, cx),
        Hit::PageBox => act(me, cx, Act::PageBox),
        Hit::ZoomBox => act(me, cx, Act::ZoomBox),
        Hit::SideTab(s) => {
            me.side = s;
            me.relayout(cx);
        }
        Hit::Thumb(i) => {
            me.go_page(cx, i, 0.0);
            if !me.lay.compact || me.doc.as_ref().is_some_and(|d| d.pages.len() > 1) {
                me.strip.begin_drag(i);
                me.drag = Some(Drag::Thumb);
            }
        }
        Hit::Row(i) => {
            let row = me.doc.as_ref().and_then(|d| d.outline.as_ref()?.get(i).cloned());
            if let Some(row) = row {
                if let Some(p) = row.page {
                    if me.nav.is_stacked() {
                        me.nav.back();
                    }
                    me.go_page(cx, p, row.y.unwrap_or(0.0));
                    me.relayout(cx);
                }
            }
        }
        Hit::Comment(i) => focus_comment(me, cx, i),
        Hit::CommentEdit(i) => {
            let text = comment(me, i).and_then(|c| c.text.clone()).unwrap_or_default();
            me.prompt(cx, t("plugin.pdf.dialog.noteText"), &text, PromptFor::EditComment(i));
        }
        Hit::CommentReply(i) => me.prompt(cx, t("plugin.pdf.dialog.reply"), "", PromptFor::Reply(i)),
        Hit::CommentDelete(i) => {
            if let Some(c) = comment(me, i) {
                let op = Op::DeleteComment { page: c.page, index: c.index };
                me.edit(cx, op);
            }
        }
        Hit::MarkRemove(i) => {
            let kind = me.doc.as_ref().and_then(|d| d.marks.get(i).cloned());
            if let Some(k) = kind {
                me.edit(cx, Op::RemoveMarks(k));
            }
        }
        Hit::Back => {
            me.nav.back();
            me.relayout(cx);
        }
        Hit::FindField => {
            me.find.field.focused = true;
            let r = field::search_parts(view::rect_of(me, Hit::FindField).unwrap_or_default(), !me.find.field.is_empty()).field;
            me.find.field.click(&me.text, r, x, FIELD_TEXT);
            cx.mark_area(me.id, me.lay.find);
        }
        Hit::FindClear => {
            me.find.field.set("");
            me.find.field.focused = true;
            me.run_find();
            cx.mark_area(me.id, me.lay.find);
            cx.mark_area(me.id, me.lay.pages);
        }
        Hit::FindPrev => me.find_step(cx, true),
        Hit::FindNext => me.find_step(cx, false),
        Hit::FindClose => me.close_find(cx),
        Hit::ModeDone => {
            if me.mode == Mode::Draw && !me.ink.is_empty() {
                save_ink(me, cx);
            }
            let m = me.mode;
            me.set_mode(cx, m);
        }
        Hit::ShapeBox | Hit::ShapeOval => {
            me.oval = h == Hit::ShapeOval;
            cx.mark_area(me.id, me.lay.mode);
        }
        Hit::Color(i) => {
            me.color = i;
            cx.mark_area(me.id, me.lay.mode);
            cx.mark_area(me.id, me.lay.pages);
        }
        Hit::SelAct(a) => me.sel_act(cx, a),
        Hit::InkSave => save_ink(me, cx),
        Hit::InkDiscard => {
            me.ink.clear();
            cx.mark_area(me.id, me.lay.pages);
        }
        Hit::EmptyOpen => me.open_dialog(cx),
        Hit::Recent(i) => {
            if let Some(r) = me.recent.get(i) {
                let p = r.path.clone();
                me.open_path(cx, p, false);
            }
        }
        Hit::Page => page_press(me, cx, x, y, clicks),
    }
}

/// A left press on a page, by the armed tool.
fn page_press(me: &mut Pdf, cx: &mut Cx<Pdf>, x: f32, y: f32, clicks: u8) {
    let Some((page, px, py)) = me.view.at(x, y) else {
        if me.sel.take().is_some() {
            cx.mark_area(me.id, me.lay.pages);
        }
        return;
    };
    match me.mode {
        Mode::Select => {
            if clicks == 1 {
                if let Some(target) = link_at(me, page, px, py) {
                    follow(me, cx, target);
                    return;
                }
            }
            let had = me.sel.take().is_some();
            if clicks >= 2 {
                if let Some(tx) = me.render.text(page) {
                    if let Some(g) = tx.nearest(px, py) {
                        let span = if clicks == 2 { tx.word_at(g) } else { tx.line_at(g) };
                        if let Some((a, b)) = span {
                            me.sel = Some(Sel { page, anchor: a, head: b });
                        }
                    }
                }
                cx.mark_area(me.id, me.lay.pages);
                return;
            }
            me.drag = Some(Drag::Text { page, from: (px, py) });
            if had {
                cx.mark_area(me.id, me.lay.pages);
            }
        }
        Mode::Note => me.prompt(cx, t("plugin.pdf.dialog.noteText"), "", PromptFor::Note { page, at: (px, py) }),
        Mode::Text => me.prompt(cx, t("plugin.pdf.dialog.textToPlace"), "", PromptFor::TextBox { page, at: (px, py) }),
        Mode::Shape | Mode::Link => me.drag = Some(Drag::Rect { page, from: (px, py), to: (px, py) }),
        Mode::Draw => {
            if me.ink.is_empty() || me.ink_page != page {
                me.ink.clear();
                me.ink_page = page;
            }
            me.ink.push(vec![[px, py]]);
            me.drag = Some(Drag::Ink);
            cx.mark_area(me.id, me.lay.pages);
        }
    }
}

/// Page coordinates of (x, y) on page `page`, clamped to it.
fn on_page(me: &Pdf, page: usize, x: f32, y: f32) -> Option<(f32, f32)> {
    let r = me.view.page_rect(page)?;
    let (w, h) = me.view.size(page)?;
    let z = me.view.zoom();
    Some((((x - r.0) / z).clamp(0.0, w), ((y - r.1) / z).clamp(0.0, h)))
}

fn drag_to(me: &mut Pdf, cx: &mut Cx<Pdf>, x: f32, y: f32) {
    let Some(d) = me.drag.clone() else { return };
    match d {
        Drag::Text { page, from } => {
            let Some((px, py)) = on_page(me, page, x, y) else { return };
            if me.sel.is_none() {
                me.start_selection(page, from);
            }
            let head = me.render.text(page).and_then(|t| t.nearest(px, py));
            if let (Some(s), Some(h)) = (&mut me.sel, head) {
                if s.head != h {
                    s.head = h;
                    cx.mark_area(me.id, me.lay.pages);
                }
            }
            edge_scroll(me, cx, y);
        }
        Drag::Rect { page, from, .. } => {
            if let Some(to) = on_page(me, page, x, y) {
                me.drag = Some(Drag::Rect { page, from, to });
                cx.mark_area(me.id, me.lay.pages);
            }
        }
        Drag::Ink => {
            let page = me.ink_page;
            if let Some((px, py)) = on_page(me, page, x, y) {
                if let Some(s) = me.ink.last_mut() {
                    let far = s.last().is_none_or(|l| (l[0] - px).abs() + (l[1] - py).abs() > 0.8);
                    if far {
                        s.push([px, py]);
                        cx.mark_area(me.id, me.lay.pages);
                    }
                }
            }
        }
        Drag::Thumb => {
            if me.strip.drag_to(x, y) {
                cx.mark_area(me.id, me.strip.view());
            }
        }
        Drag::Pan { last } => {
            if me.view.scroll_by(last.0 - x, last.1 - y) {
                me.sync_page(cx);
                cx.mark_area(me.id, me.lay.pages);
            }
            me.drag = Some(Drag::Pan { last: (x, y) });
        }
    }
}

/// Selecting past the top or the bottom scrolls the pages.
fn edge_scroll(me: &mut Pdf, cx: &mut Cx<Pdf>, y: f32) {
    let v = me.lay.pages;
    let d = if y < v.1 + 20.0 {
        -30.0
    } else if y > v.1 + v.3 - 20.0 {
        30.0
    } else {
        return;
    };
    if me.view.scroll_by(0.0, d) {
        me.sync_page(cx);
        cx.mark_area(me.id, me.lay.pages);
    }
}

fn release(me: &mut Pdf, cx: &mut Cx<Pdf>) {
    let Some(d) = me.drag.take() else { return };
    match d {
        Drag::Text { .. } => {
            // A press without a drag selects nothing.
            if me.sel.is_some_and(|s| s.anchor == s.head) {
                me.sel = None;
            }
            cx.mark_area(me.id, me.lay.pages);
        }
        Drag::Rect { page, from, to } => {
            cx.mark_area(me.id, me.lay.pages);
            if (from.0 - to.0).abs() < 4.0 || (from.1 - to.1).abs() < 4.0 {
                return;
            }
            let rect = [from.0, from.1, to.0, to.1];
            if me.mode == Mode::Link {
                me.prompt(cx, t("plugin.pdf.dialog.linkUrl"), "https://", PromptFor::Link { page, rect });
            } else if let Some(doc) = &me.doc {
                let user = doc.user_rect(page, rect);
                let kind = if me.oval { "oval" } else { "box" };
                let color = Some(crate::COLORS[me.color]);
                me.edit(cx, Op::Annotate { page, kind: kind.into(), rects: vec![user], text: String::new(), color, font_size: 12.0 });
            }
        }
        Drag::Ink => {}
        Drag::Thumb => {
            if let Some((from, to)) = me.strip.end_drag() {
                if from != to {
                    me.edit(cx, Op::Move { from, to });
                }
            }
            cx.mark_area(me.id, me.strip.view());
        }
        Drag::Pan { .. } => {}
    }
}

fn save_ink(me: &mut Pdf, cx: &mut Cx<Pdf>) {
    let Some(d) = &me.doc else { return };
    let page = me.ink_page;
    let strokes: Vec<Vec<[f64; 2]>> = me
        .ink
        .iter()
        .filter(|s| !s.is_empty())
        .map(|s| {
            s.iter()
                .map(|p| {
                    let u = d.user_point(page, p[0], p[1]);
                    [u[0] as f64, u[1] as f64]
                })
                .collect()
        })
        .collect();
    me.ink.clear();
    if !strokes.is_empty() {
        let color = Some(crate::COLORS[me.color]);
        me.edit(cx, Op::Ink { page, strokes, color });
    }
    cx.mark_area(me.id, me.lay.pages);
}

fn sel_contains(me: &mut Pdf, x: f32, y: f32) -> bool {
    let Some(s) = me.sel else { return false };
    let rects = me.selection_rects();
    rects.iter().any(|r| inside(inflate(me.view.rect_to_screen(s.page, *r), 4.0), x, y))
}

fn link_at(me: &Pdf, page: usize, px: f32, py: f32) -> Option<LinkTarget> {
    let d = me.doc.as_ref()?;
    d.links.iter().filter(|l| l.page == page).find_map(|l| {
        let r = d.view_rect(page, l.rect);
        (px >= r[0] && px <= r[2] && py >= r[1] && py <= r[3]).then(|| l.target.clone())
    })
}

fn follow(me: &mut Pdf, cx: &mut Cx<Pdf>, target: LinkTarget) {
    match target {
        LinkTarget::Page(p, dest) => {
            let y = me.doc.as_ref().and_then(|d| {
                let info = d.pages.get(p)?;
                let top = match dest {
                    DestView::Xyz { top, .. } => top,
                    DestView::FitH { top } => top,
                    _ => None,
                }?;
                Some(info.user_to_view(0.0, top)[1])
            });
            me.go_page(cx, p, y.unwrap_or(0.0));
        }
        LinkTarget::Uri(u) if u.starts_with("http://") || u.starts_with("https://") || u.starts_with("mailto:") => {
            lite_core::open::later(u);
        }
        _ => {}
    }
}

fn comment(me: &Pdf, i: usize) -> Option<lite_pdf_core::craft::Comment> {
    me.doc.as_ref()?.comments.as_ref()?.get(i).cloned()
}

/// The panel points at comment `i`: the pages show it.
fn focus_comment(me: &mut Pdf, cx: &mut Cx<Pdf>, i: usize) {
    let Some(c) = comment(me, i) else { return };
    let Some(d) = &me.doc else { return };
    let r = d.view_rect(c.page, c.rect);
    me.focus_comment = Some(i);
    if me.nav.is_stacked() {
        me.nav.back();
        me.relayout(cx);
    }
    me.view.reveal(c.page, r);
    me.sync_page(cx);
    cx.mark_area(me.id, me.lay.pages);
    cx.mark_area(me.id, me.lay.panel);
}

// ---------- Actions and menus ----------

pub fn act(me: &mut Pdf, cx: &mut Cx<Pdf>, a: Act) {
    let cur = me.view.current();
    match a {
        Act::Side => {
            if me.lay.compact || me.side == Side::Pages {
                me.side_open = !me.side_open;
            } else {
                me.side = Side::Pages;
                me.side_open = true;
            }
            me.relayout(cx);
        }
        Act::Prev => me.go_page(cx, cur.saturating_sub(1), 0.0),
        Act::Next => me.go_page(cx, cur + 1, 0.0),
        Act::PageBox => {
            let v = (cur + 1).to_string();
            let msg = i18n::tf("plugin.pdf.dialog.goTo", &[("count", &me.view.len().to_string())]);
            me.prompt(cx, &msg, &v, PromptFor::GoTo);
        }
        Act::ZoomOut => me.zoom_by(cx, -1, None),
        Act::ZoomIn => me.zoom_by(cx, 1, None),
        Act::ZoomBox => {
            let pct = (me.view.zoom() * 100.0).round();
            let mut entries = vec![
                Entry::Item(Item::new(cmd::ZOOM_WIDTH, t("plugin.pdf.zoom.fitWidth"), "ui/expand").checked(me.zoom == Zoom::Width)),
                Entry::Item(Item::new(cmd::ZOOM_PAGE, t("plugin.pdf.zoom.fitPage"), "ui/doc").checked(me.zoom == Zoom::Page)),
                Entry::Separator,
            ];
            for (i, z) in ZOOMS.iter().enumerate() {
                let on = matches!(me.zoom, Zoom::Fixed(_)) && (z - pct).abs() < 0.5;
                entries.push(Entry::Item(Item::new(cmd::ZOOM + i as u32, format!("{z}%"), "ui/zoom-in").checked(on)));
            }
            let anchor = me.bar.rect_of(Act::ZoomBox).or(me.bar.more).unwrap_or((me.w - 40.0, 8.0, 32.0, 32.0));
            open_menu(me, cx, ContextMenu::open(&me.text, entries, anchor, (me.w, me.h)), MenuFor::Zoom);
        }
        Act::Fit => {
            let z = if me.zoom == Zoom::Width { Zoom::Page } else { Zoom::Width };
            me.set_zoom(cx, z, None);
        }
        Act::Find => {
            if me.find.open {
                me.close_find(cx);
            } else {
                me.open_find(cx);
            }
        }
        Act::Note => me.set_mode(cx, Mode::Note),
        Act::TextBox => me.set_mode(cx, Mode::Text),
        Act::Draw => me.set_mode(cx, Mode::Draw),
        Act::Shape => me.set_mode(cx, Mode::Shape),
        Act::Link => me.set_mode(cx, Mode::Link),
        Act::Comments => me.toggle_panel(cx, Pane::Comments),
        Act::Outline => me.toggle_panel(cx, Pane::Outline),
        Act::Undo => me.step(cx, false),
        Act::Redo => me.step(cx, true),
        Act::Save => me.save(cx),
        Act::SaveAs => me.save_as_dialog(cx),
        Act::Print => me.print(cx),
        Act::Open => me.open_dialog(cx),
    }
}

fn open_menu(me: &mut Pdf, cx: &mut Cx<Pdf>, m: ContextMenu, what: MenuFor) {
    me.bar.close_menu();
    me.fx.reset();
    me.menu = Some((m, what));
    cx.mark(me.id);
}

/// The documents menu: open, the recent files, save, and the whole-document edits.
pub fn doc_menu(me: &mut Pdf, cx: &mut Cx<Pdf>) {
    let has = me.doc.is_some();
    let dirty = me.doc.as_ref().is_some_and(|d| d.dirty());
    let current = me.doc.as_ref().map(|d| d.path.clone());
    let recent: Vec<PathBuf> = me.recent.iter().map(|r| r.path.clone()).filter(|p| Some(p) != current.as_ref()).take(8).collect();
    let mut entries = vec![Entry::Item(Item::new(cmd::OPEN, t("plugin.pdf.menu.importPdf"), "ui/folder-open"))];
    if !recent.is_empty() {
        let rows = recent.iter().enumerate().map(|(i, p)| Entry::Item(Item::new(cmd::RECENT + i as u32, crate::store::title_of(p), "ui/doc"))).collect();
        entries.push(Entry::Submenu(Item::new(0, t("plugin.pdf.menu.recent"), "ui/list"), rows));
    }
    entries.push(Entry::Item(Item::new(cmd::SAVE, t("plugin.pdf.toolbar.save"), "ui/save").disabled(!dirty)));
    entries.push(Entry::Item(Item::new(cmd::SAVE_AS, t("plugin.pdf.toolbar.saveAs"), "ui/download").disabled(!has)));
    if lite_core::print::available() {
        entries.push(Entry::Item(Item::new(cmd::PRINT, t("plugin.pdf.toolbar.print"), "ui/printer").disabled(!has)));
    }
    entries.push(Entry::Separator);
    entries.push(Entry::Item(Item::new(cmd::MERGE, t("plugin.pdf.menu.mergeFrom"), "ui/layers").disabled(!has)));
    entries.push(Entry::Item(Item::new(cmd::HEADER_FOOTER, t("plugin.pdf.menu.headerFooter"), "ui/heading").disabled(!has)));
    entries.push(Entry::Item(Item::new(cmd::WATERMARK, t("plugin.pdf.menu.watermark"), "ui/droplet").disabled(!has)));
    entries.push(Entry::Item(Item::new(cmd::REPLACE, t("plugin.pdf.menu.findReplace"), "ui/search").disabled(!has)));
    if !me.lay.compact {
        entries.push(Entry::Separator);
        entries.push(Entry::Item(Item::new(cmd::OUTLINE, t("plugin.pdf.outline.title"), "ui/list").disabled(!has).checked(me.side_open && me.side == Side::Outline)));
    }
    let anchor = me.lay.doc_btn;
    open_menu(me, cx, ContextMenu::open(&me.text, entries, anchor, (me.w, me.h)), MenuFor::Doc(recent));
}

/// The page menu (right click on a page or a thumbnail): LiteAura's page actions.
fn page_menu(me: &mut Pdf, cx: &mut Cx<Pdf>, page: usize, anchor: Option<R>, at: (f32, f32)) {
    let n = me.view.len();
    let label = i18n::tf("plugin.pdf.page.label", &[("page", &(page + 1).to_string())]);
    let entries = vec![
        Entry::Heading(label),
        Entry::Item(Item::new(cmd::ROT_LEFT, t("plugin.pdf.page.rotateLeft"), "ui/rotate-left")),
        Entry::Item(Item::new(cmd::ROT_RIGHT, t("plugin.pdf.page.rotateRight"), "ui/rotate-right")),
        Entry::Item(Item::new(cmd::DUPLICATE, t("plugin.pdf.page.duplicate"), "ui/copy")),
        Entry::Item(Item::new(cmd::INSERT, t("plugin.pdf.page.insertBlank"), "ui/plus")),
        Entry::Item(Item::new(cmd::EARLIER, t("plugin.pdf.page.moveEarlier"), "ui/chevron-up").disabled(page == 0)),
        Entry::Item(Item::new(cmd::LATER, t("plugin.pdf.page.moveLater"), "ui/chevron-down").disabled(page + 1 >= n)),
        Entry::Item(Item::new(cmd::EXTRACT, t("plugin.pdf.page.extract"), "ui/upload")),
        Entry::Separator,
        Entry::Item(Item::new(cmd::DELETE_PAGE, t("plugin.pdf.page.delete"), "ui/trash").disabled(n <= 1)),
    ];
    let m = match anchor {
        Some(r) => ContextMenu::open(&me.text, entries, r, (me.w, me.h)),
        None => ContextMenu::at(&me.text, entries, at.0, at.1, (me.w, me.h)),
    };
    open_menu(me, cx, m, MenuFor::Page(page));
}

fn menu_item(me: &mut Pdf, cx: &mut Cx<Pdf>, what: MenuFor, id: u32) {
    match what {
        MenuFor::Doc(recent) => match id {
            cmd::OPEN => me.open_dialog(cx),
            cmd::SAVE => me.save(cx),
            cmd::SAVE_AS => me.save_as_dialog(cx),
            cmd::PRINT => me.print(cx),
            cmd::MERGE => me.choose(cx, lite_ui::filechooser::Options::open(false).title(t("plugin.pdf.menu.mergeFrom")), Choose::Merge),
            cmd::HEADER_FOOTER => header_footer(me, cx),
            cmd::WATERMARK => me.prompt(cx, t("plugin.pdf.dialog.watermarkText"), t("plugin.pdf.dialog.watermarkDefault"), PromptFor::Watermark),
            cmd::REPLACE => replace_form(me, cx),
            cmd::OUTLINE => {
                if me.side_open && me.side == Side::Outline {
                    me.side_open = false;
                } else {
                    me.side = Side::Outline;
                    me.side_open = true;
                }
                me.relayout(cx);
            }
            id if id >= cmd::RECENT => {
                if let Some(p) = recent.get((id - cmd::RECENT) as usize) {
                    me.open_path(cx, p.clone(), false);
                }
            }
            _ => {}
        },
        MenuFor::Page(page) => match id {
            cmd::ROT_LEFT => me.edit(cx, Op::Rotate { pages: Some(vec![page]), degrees: -90 }),
            cmd::ROT_RIGHT => me.edit(cx, Op::Rotate { pages: Some(vec![page]), degrees: 90 }),
            cmd::DUPLICATE => me.edit(cx, Op::Duplicate(page)),
            cmd::INSERT => me.edit(cx, Op::InsertBlank { after: Some(page), count: 1 }),
            cmd::EARLIER if page > 0 => me.edit(cx, Op::Move { from: page, to: page - 1 }),
            cmd::LATER => me.edit(cx, Op::Move { from: page, to: page + 1 }),
            cmd::EXTRACT => {
                let base = me.doc.as_ref().map(|d| d.name().trim_end_matches(".pdf").to_string()).unwrap_or_default();
                let name = format!("{base}-{}.pdf", page + 1);
                me.choose(cx, lite_ui::filechooser::Options::save(&name), Choose::Extract(page));
            }
            cmd::DELETE_PAGE => {
                if me.view.len() <= 1 {
                    me.toast(cx, t("plugin.pdf.toast.onlyPage").to_string(), true);
                } else {
                    me.edit(cx, Op::DeletePages(vec![page]));
                }
            }
            _ => {}
        },
        MenuFor::Selection => match id {
            cmd::COPY => me.copy(cx),
            cmd::HIGHLIGHT => me.sel_act(cx, crate::SelAct::Highlight),
            _ => {}
        },
        MenuFor::Zoom => match id {
            cmd::ZOOM_WIDTH => me.set_zoom(cx, Zoom::Width, None),
            cmd::ZOOM_PAGE => me.set_zoom(cx, Zoom::Page, None),
            id if id >= cmd::ZOOM => {
                if let Some(z) = ZOOMS.get((id - cmd::ZOOM) as usize) {
                    me.set_zoom(cx, Zoom::Fixed(z / 100.0), None);
                }
            }
            _ => {}
        },
    }
}

fn header_footer(me: &mut Pdf, cx: &mut Cx<Pdf>) {
    let f = Form::new(t("plugin.pdf.hf.title"), t("plugin.pdf.hf.apply"), t("plugin.pdf.edit.cancel"))
        .text(t("plugin.pdf.hf.headerLeft"), "", "")
        .text(t("plugin.pdf.hf.headerCenter"), "", "")
        .text(t("plugin.pdf.hf.headerRight"), "", "")
        .text(t("plugin.pdf.hf.footerLeft"), "", "")
        .text(t("plugin.pdf.hf.footerCenter"), t("plugin.pdf.hf.pageOf"), "")
        .text(t("plugin.pdf.hf.footerRight"), "", t("plugin.pdf.hf.tokens"));
    me.form(cx, f, FormFor::HeaderFooter);
}

fn replace_form(me: &mut Pdf, cx: &mut Cx<Pdf>) {
    let find = me.selected_text().filter(|s| !s.contains('\n')).unwrap_or_else(|| me.find.field.text().to_string());
    let f = Form::new(t("plugin.pdf.find.title"), t("plugin.pdf.find.go"), t("plugin.pdf.edit.cancel")).text(t("plugin.pdf.find.find"), &find, "").text(t("plugin.pdf.find.replace"), "", t("plugin.pdf.find.note"));
    me.form(cx, f, FormFor::Replace);
}

// ---------- Dialogs ----------

fn dialog_pointer(me: &mut Pdf, cx: &mut Cx<Pdf>, ev: Pointer) {
    let Pointer::Press { x, y, .. } = ev else { return };
    let e = match &mut me.dialog {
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
        Some(Dialog::Form(f, _)) => f.press(&me.text, x, y),
        None => DialogEvent::None,
    };
    dialog_event(me, cx, e);
}

fn dialog_event(me: &mut Pdf, cx: &mut Cx<Pdf>, e: DialogEvent) {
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
                Dialog::Confirm(_, Ask::Discard(Some(p))) => {
                    if let Some(doc) = &mut me.doc {
                        doc.saved = doc.bytes.clone();
                    }
                    me.open_path(cx, p, true);
                }
                Dialog::Confirm(_, Ask::Discard(None)) => me.close_window(cx, true),
                Dialog::Prompt(p, what) => prompt_done(me, cx, p.value().to_string(), what),
                Dialog::Form(f, FormFor::HeaderFooter) => {
                    let v: [String; 6] = std::array::from_fn(|i| f.value(i).trim().to_string());
                    if v.iter().any(|s| !s.is_empty()) {
                        me.edit(cx, Op::HeaderFooter(Box::new(v)));
                    }
                }
                Dialog::Form(f, FormFor::Replace) => {
                    let (old, new) = (f.value(0).to_string(), f.value(1).to_string());
                    if !old.is_empty() {
                        me.edit(cx, Op::Replace { page: None, old, new });
                    }
                }
            }
        }
    }
}

fn prompt_done(me: &mut Pdf, cx: &mut Cx<Pdf>, value: String, what: PromptFor) {
    let text = value.trim().to_string();
    let Some(d) = &me.doc else { return };
    let color = Some(crate::COLORS[me.color]);
    let op = match what {
        PromptFor::GoTo => {
            if let Ok(n) = text.parse::<usize>() {
                me.go_page(cx, n.saturating_sub(1), 0.0);
            }
            return;
        }
        _ if text.is_empty() => return,
        PromptFor::Note { page, at } => {
            let u = d.user_point(page, at.0, at.1);
            Op::Annotate { page, kind: "note".into(), rects: vec![[u[0], u[1] - 20.0, 20.0, 20.0]], text, color: None, font_size: 12.0 }
        }
        PromptFor::SelComment { page, rects } => Op::Annotate { page, kind: "highlight".into(), rects, text, color: None, font_size: 12.0 },
        PromptFor::TextBox { page, at } => {
            let size = 14.0;
            let lines = text.lines().count().max(1) as f32;
            let longest = text.lines().map(|l| l.chars().count()).max().unwrap_or(1) as f32;
            let (w, h) = ((longest * size * 0.55 + 12.0).clamp(40.0, 400.0), lines * size * 1.3 + 8.0);
            let u = d.user_rect(page, [at.0, at.1, at.0 + w, at.1 + h]);
            Op::Annotate { page, kind: "free_text".into(), rects: vec![u], text, color, font_size: size }
        }
        PromptFor::Link { page, rect } => {
            if text == "https://" {
                return;
            }
            let u = d.user_rect(page, rect);
            Op::Annotate { page, kind: "link".into(), rects: vec![u], text, color: None, font_size: 12.0 }
        }
        PromptFor::Watermark => Op::Watermark { pages: None, text },
        PromptFor::EditComment(i) => {
            let Some(c) = comment(me, i) else { return };
            Op::CommentText { page: c.page, index: c.index, text }
        }
        PromptFor::Reply(i) => {
            let Some(c) = comment(me, i) else { return };
            Op::Reply { page: c.page, index: c.index, text }
        }
    };
    me.edit(cx, op);
}

// ---------- Keys ----------

pub fn key(me: &mut Pdf, cx: &mut Cx<Pdf>, k: Key) {
    if let Some((fc, _)) = &mut me.chooser {
        let e = fc.key(k);
        return me.chooser_event(cx, e);
    }
    if let Some(d) = &mut me.dialog {
        let e = match d {
            Dialog::Confirm(..) => match k.code {
                code::ESC => DialogEvent::Cancel,
                code::ENTER => DialogEvent::Submit,
                _ => DialogEvent::None,
            },
            Dialog::Prompt(p, _) => p.key(k),
            Dialog::Form(f, _) => f.key(k),
        };
        return dialog_event(me, cx, e);
    }
    if me.menu.is_some() || me.bar.menu_open() {
        if k.code == code::ESC {
            me.menu = None;
            me.bar.close_menu();
            cx.mark(me.id);
        }
        return;
    }
    let ctrl = k.ctrl;
    let letter = k.letter.map(|c| c.to_ascii_lowercase());
    // The find field.
    if me.find.open && me.find.field.focused && !ctrl {
        match k.code {
            code::ESC => return me.close_find(cx),
            code::ENTER | code::F3 => return me.find_step(cx, k.shift),
            _ => {}
        }
        match me.find.field.key(k) {
            FieldEvent::Changed => {
                me.find.due = Some(Instant::now() + FIND_DELAY);
                cx.mark_area(me.id, me.lay.find);
                return;
            }
            FieldEvent::Moved => {
                cx.mark_area(me.id, me.lay.find);
                return;
            }
            FieldEvent::Submit => return me.find_step(cx, k.shift),
            FieldEvent::Ignored => {}
        }
    }
    if ctrl {
        match letter {
            Some('o') => me.open_dialog(cx),
            Some('s') if k.shift => me.save_as_dialog(cx),
            Some('s') => me.save(cx),
            Some('p') => me.print(cx),
            Some('f') => me.open_find(cx),
            Some('z') if k.shift => me.step(cx, true),
            Some('z') => me.step(cx, false),
            Some('y') => me.step(cx, true),
            Some('c') => me.copy(cx),
            Some('w') | Some('q') => me.close_window(cx, false),
            Some('0') => me.set_zoom(cx, Zoom::Width, None),
            Some('=') | Some('+') => me.zoom_by(cx, 1, None),
            Some('-') => me.zoom_by(cx, -1, None),
            Some('a') => {
                // The whole page under view.
                let p = me.view.current();
                if let Some(t) = me.render.text(p) {
                    if !t.glyphs.is_empty() {
                        me.sel = Some(Sel { page: p, anchor: 0, head: t.glyphs.len() - 1 });
                        cx.mark_area(me.id, me.lay.pages);
                    }
                }
            }
            _ => {}
        }
        return;
    }
    let v = me.lay.pages;
    let scroll = |me: &mut Pdf, cx: &mut Cx<Pdf>, dx: f32, dy: f32| {
        if me.view.scroll_by(dx, dy) {
            me.sync_page(cx);
            cx.mark_area(me.id, me.lay.pages);
        }
    };
    let cur = me.view.current();
    match k.code {
        code::ESC => {
            if me.sel.take().is_some() {
                cx.mark_area(me.id, me.lay.pages);
            } else if me.mode != Mode::Select {
                let m = me.mode;
                me.set_mode(cx, m);
            } else if me.find.open {
                me.close_find(cx);
            } else if me.nav.depth() > 0 {
                me.nav.back();
                me.relayout(cx);
            } else if me.focus_comment.take().is_some() {
                cx.mark_area(me.id, me.lay.pages);
                cx.mark_area(me.id, me.lay.panel);
            }
        }
        code::F3 => me.find_step(cx, k.shift),
        code::PAGE_DOWN => scroll(me, cx, 0.0, v.3 * 0.9),
        code::PAGE_UP => scroll(me, cx, 0.0, -v.3 * 0.9),
        code::DOWN => scroll(me, cx, 0.0, 48.0),
        code::UP => scroll(me, cx, 0.0, -48.0),
        code::LEFT => {
            if me.view.content().0 > v.2 + 1.0 {
                scroll(me, cx, -48.0, 0.0)
            } else {
                me.go_page(cx, cur.saturating_sub(1), 0.0)
            }
        }
        code::RIGHT => {
            if me.view.content().0 > v.2 + 1.0 {
                scroll(me, cx, 48.0, 0.0)
            } else {
                me.go_page(cx, cur + 1, 0.0)
            }
        }
        code::HOME => me.go_page(cx, 0, 0.0),
        code::END => me.go_page(cx, me.view.len().saturating_sub(1), 0.0),
        _ => match k.text() {
            Some(' ') => scroll(me, cx, 0.0, if k.shift { -v.3 * 0.9 } else { v.3 * 0.9 }),
            Some('c') | Some('C') => me.set_mode(cx, Mode::Note),
            Some('t') | Some('T') => me.set_mode(cx, Mode::Text),
            Some('d') | Some('D') => me.set_mode(cx, Mode::Draw),
            Some('r') | Some('R') => me.set_mode(cx, Mode::Shape),
            Some('l') | Some('L') => me.set_mode(cx, Mode::Link),
            Some('+') | Some('=') => me.zoom_by(cx, 1, None),
            Some('-') => me.zoom_by(cx, -1, None),
            _ => {}
        },
    }
}

// ---------- Headless tests ----------

/// `debug …` messages: drive the window without a pointer.
pub fn debug(me: &mut Pdf, cx: &mut Cx<Pdf>, d: &str) {
    let mut it = d.split_whitespace();
    let what = it.next().unwrap_or("");
    let rest: Vec<&str> = it.collect();
    let num = |i: usize| rest.get(i).and_then(|s| s.parse::<f32>().ok());
    match what {
        "zoom" => match rest.first().copied() {
            Some("width") => me.set_zoom(cx, Zoom::Width, None),
            Some("page") => me.set_zoom(cx, Zoom::Page, None),
            _ => {
                if let Some(z) = num(0) {
                    me.set_zoom(cx, Zoom::Fixed(z / 100.0), None);
                }
            }
        },
        "page" => {
            if let Some(p) = num(0) {
                me.go_page(cx, (p as usize).saturating_sub(1), num(1).unwrap_or(0.0));
            }
        }
        "scroll" => {
            if me.view.scroll_by(0.0, num(0).unwrap_or(0.0)) {
                me.sync_page(cx);
                cx.mark_area(me.id, me.lay.pages);
            }
        }
        "find" => {
            me.open_find(cx);
            me.find.field.set(&rest.join(" "));
            me.run_find();
            me.relayout(cx);
        }
        "next" => me.find_step(cx, false),
        "select" => {
            // select <page> <from glyph> <to glyph>
            if let (Some(p), Some(a), Some(b)) = (num(0), num(1), num(2)) {
                me.sel = Some(Sel { page: (p as usize).saturating_sub(1), anchor: a as usize, head: b as usize });
                me.want();
                cx.mark_area(me.id, me.lay.pages);
            }
        }
        "side" => {
            match rest.first().copied() {
                Some("outline") => {
                    me.side = Side::Outline;
                    me.side_open = true;
                }
                Some("off") => me.side_open = false,
                _ => {
                    me.side = Side::Pages;
                    me.side_open = true;
                }
            }
            me.relayout(cx);
        }
        "comments" => me.toggle_panel(cx, Pane::Comments),
        "outline" => me.toggle_panel(cx, Pane::Outline),
        "focus" => {
            if let Some(i) = num(0) {
                focus_comment(me, cx, i as usize);
            }
        }
        "mode" => {
            let m = match rest.first().copied() {
                Some("note") => Mode::Note,
                Some("text") => Mode::Text,
                Some("draw") => Mode::Draw,
                Some("shape") => Mode::Shape,
                Some("link") => Mode::Link,
                _ => Mode::Select,
            };
            me.mode = Mode::Select;
            me.set_mode(cx, m);
        }
        "ink" => {
            // A demo stroke on the current page.
            me.mode = Mode::Draw;
            me.ink_page = me.view.current();
            me.ink = vec![(0..40).map(|i| [80.0 + i as f32 * 6.0, 200.0 + (i as f32 * 0.4).sin() * 30.0]).collect()];
            me.relayout(cx);
        }
        "menu" => match rest.first().copied() {
            Some("page") => {
                let p = me.view.current();
                let r = me.view.page_rect(p).unwrap_or_default();
                page_menu(me, cx, p, None, (r.0 + 80.0, me.lay.pages.1 + 80.0));
            }
            Some("zoom") => act(me, cx, Act::ZoomBox),
            Some("more") => {
                let (page, zoom) = (me.page_label.clone(), me.zoom_label.clone());
                let acts = view::actions(me, &page, &zoom);
                me.bar.toggle_menu(&me.text, &acts, (me.w, me.h));
                cx.mark(me.id);
            }
            _ => doc_menu(me, cx),
        },
        "dialog" => match rest.first().copied() {
            Some("hf") => header_footer(me, cx),
            Some("replace") => replace_form(me, cx),
            Some("watermark") => me.prompt(cx, t("plugin.pdf.dialog.watermarkText"), t("plugin.pdf.dialog.watermarkDefault"), PromptFor::Watermark),
            _ => me.open_dialog(cx),
        },
        "edit" => match rest.first().copied() {
            Some("rotate") => me.edit(cx, Op::Rotate { pages: Some(vec![me.view.current()]), degrees: 90 }),
            Some("highlight") => me.sel_act(cx, crate::SelAct::Highlight),
            Some("watermark") => me.edit(cx, Op::Watermark { pages: None, text: rest.get(1).unwrap_or(&"DRAFT").to_string() }),
            _ => {}
        },
        "undo" => me.step(cx, false),
        "save" => me.save(cx),
        "close" => {
            me.menu = None;
            me.dialog = None;
            me.chooser = None;
            me.bar.close_menu();
            cx.mark(me.id);
        }
        "stats" => {
            let (pages, thumbs) = me.render.held();
            eprintln!(
                "{}: pages {} current {} zoom {:.2} pictures {:.1} MB, thumbnails {:.1} MB, busy {} sel {:?}",
                crate::APP,
                me.view.len(),
                me.view.current() + 1,
                me.view.zoom(),
                pages as f64 / 1048576.0,
                thumbs as f64 / 1048576.0,
                me.render.busy(),
                me.selected_text().map(|s| s.chars().take(60).collect::<String>())
            );
        }
        "quit" => cx.quit(),
        _ => eprintln!("{}: unknown debug command {d:?}", crate::APP),
    }
}
