//! Layout and painting: the bar, the page rail (or the bookmarks), the pages
//! with their overlays (find matches, the selection, a shape being dragged, a
//! drawing), the Comments panel, the find and tool rows, the selection bar,
//! then the menus, dialogs, the file chooser and the toast. The rail and the
//! Comments are columns from the window's top to its foot, as in every app; the
//! document lies between them on calm ground, its bar over it. Every part is
//! placed in [`Pdf::relayout`]; a paint draws only what the damaged area holds.

use lite_ui::app::Cx;
use lite_ui::button::{icon_button, tool_button, Button, ButtonKind, ICON};
use lite_ui::canvas::{clipped, fill_rect, fill_rrect, Canvas};
use lite_ui::color::{fade, rgba};
use lite_ui::compact::{self, Action};
use lite_ui::data;
use lite_ui::field;
use lite_ui::icons::IconFn;
use lite_ui::pages::{self, cut, fill_cut};
use lite_ui::panes::{self, Frame};
use lite_ui::text::Weight;
use lite_ui::tiny_skia::{Color, PathBuilder, Stroke, Transform};
use lite_ui::parts;
use lite_ui::text::baseline;
use lite_ui::{chrome, feedback, glass, i18n, media, theme, top, widgets, R};

use crate::render::{self, Key as RKey};
use crate::{icons, t, Act, Dialog, Hit, Mode, Pane, Pdf, SelAct, Side, COLORS};

pub const HEADER: f32 = top::H;
pub const ROW: f32 = 48.0;
pub const STRIP_H: f32 = 92.0;
pub const SIDE_W: f32 = 180.0;
pub const OUTLINE_W: f32 = parts::SIDE_W;
/// The column's switch, or the panel's title, over what scrolls in it.
pub const TABS_H: f32 = 52.0;
/// Where a column's content starts.
const COLUMN_TOP: f32 = parts::SIDE_TOP;
/// A recent file on the empty page, and the most of them.
const RECENT_H: f32 = parts::ROW_TWO;
const RECENTS: usize = 6;
pub const OUTLINE_ROW: f32 = 34.0;
const BTN: f32 = 32.0;
/// The compact rail's thumbnails are this tall.
const STRIP_THUMB: f32 = 64.0;

fn c(key: &str) -> Color {
    theme::current().color(key)
}

pub fn rgb(v: [f32; 3]) -> Color {
    Color::from_rgba(v[0], v[1], v[2], 1.0).unwrap_or(Color::BLACK)
}

/// The bar's actions (LiteAura's window bar: pages, zoom, the markup tools,
/// Comments, history, Save, Open). `page` and `zoom` are the boxes' texts.
pub fn actions<'a>(me: &Pdf, page: &'a str, zoom: &'a str) -> Vec<Action<'a, Act>> {
    if me.nav.is_stacked() && me.nav.top() != Pane::Doc {
        // The comments or the bookmarks cover the document: only Back is there.
        return Vec::new();
    }
    actions_of(me, page, zoom, me.lay.compact)
}

/// The bar's actions, the rare ones in its menu; a compact bar's menu has some more.
pub fn actions_of<'a>(me: &Pdf, page: &'a str, zoom: &'a str, compact: bool) -> Vec<Action<'a, Act>> {
    let has = me.doc.is_some();
    let n = me.view.len();
    let cur = me.view.current();
    let dirty = me.doc.as_ref().is_some_and(|d| d.dirty());
    let undo = me.doc.as_ref().is_some_and(|d| !d.undo.is_empty());
    let redo = me.doc.as_ref().is_some_and(|d| !d.redo.is_empty());
    let busy = me.busy.is_some();
    let m = me.mode;
    let tool = |a: Act, icon: IconFn, key: &'static str, on: Mode| Action::icon(a, icon, t(key)).active(m == on).disabled(!has);
    let mut v = vec![
        Action::icon(Act::Side, icons::grid as IconFn, t("plugin.pdf.rail.pages")).active(me.side_open).disabled(!has),
        Action::icon(Act::Prev, icons::chevron_left, t("plugin.pdf.toolbar.previousPage")).disabled(!has || cur == 0),
        Action::button(Act::PageBox, page, ButtonKind::Ghost).disabled(!has),
        Action::icon(Act::Next, icons::chevron_right, t("plugin.pdf.toolbar.nextPage")).disabled(!has || cur + 1 >= n),
        Action::icon(Act::ZoomOut, icons::zoom_out, t("plugin.pdf.toolbar.zoomOut")).disabled(!has),
        Action::button(Act::ZoomBox, zoom, ButtonKind::Ghost).disabled(!has),
        Action::icon(Act::ZoomIn, icons::zoom_in, t("plugin.pdf.toolbar.zoomIn")).disabled(!has),
        Action::icon(Act::Find, icons::search, t("plugin.pdf.find.find")).active(me.find.open).disabled(!has),
        tool(Act::Note, icons::comment, "plugin.pdf.toolbar.mode.note", Mode::Note),
        tool(Act::TextBox, icons::text_box, "plugin.pdf.toolbar.mode.text", Mode::Text),
        tool(Act::Draw, icons::draw, "plugin.pdf.toolbar.mode.draw", Mode::Draw),
        tool(Act::Shape, icons::shape, "plugin.pdf.toolbar.mode.shape", Mode::Shape).in_menu(),
        tool(Act::Link, icons::link, "plugin.pdf.toolbar.mode.link", Mode::Link).in_menu(),
        Action::icon(Act::Comments, icons::list, t("plugin.pdf.toolbar.comments")).active(comments_shown(me)).disabled(!has).keep(),
        Action::icon(Act::Undo, icons::undo, t("plugin.pdf.toolbar.undo")).disabled(!undo || busy),
        Action::icon(Act::Redo, icons::redo, t("plugin.pdf.toolbar.redo")).disabled(!redo || busy),
        Action::icon(Act::Save, icons::save, t("plugin.pdf.toolbar.save")).disabled(!dirty || busy).keep(),
        Action::icon(Act::Open, icons::folder_open, t("plugin.pdf.menu.importPdf")).in_menu(),
    ];
    if lite_core::print::available() {
        v.insert(v.len() - 1, Action::icon(Act::Print, icons::printer, t("plugin.pdf.toolbar.print")).disabled(!has).in_menu());
    }
    if compact {
        // The room of one more button: the page tells more than its arrow.
        v.swap(1, 2);
        v.push(Action::icon(Act::Outline, icons::list, t("plugin.pdf.outline.title")).in_menu().disabled(!has));
        v.push(Action::icon(Act::SaveAs, icons::download, t("plugin.pdf.toolbar.saveAs")).in_menu().disabled(!has));
    }
    v
}

pub fn comments_shown(me: &Pdf) -> bool {
    if me.nav.is_stacked() {
        me.nav.top() == Pane::Comments
    } else {
        me.panel_open
    }
}

/// Where hit `h` is on screen (to repaint its hover).
pub fn rect_of(me: &Pdf, h: Hit) -> Option<R> {
    match h {
        Hit::Act(a) => me.bar.rect_of(a),
        Hit::More => me.bar.more,
        Hit::Thumb(i) => me.strip.slot(i),
        Hit::Row(_) => Some(me.lay.side),
        Hit::Comment(_) | Hit::CommentEdit(_) | Hit::CommentReply(_) | Hit::CommentDelete(_) | Hit::MarkRemove(_) => Some(me.lay.panel),
        Hit::Recent(_) => Some(me.lay.body),
        _ => me.lay.parts.iter().find(|(_, x)| *x == h).map(|(r, _)| *r),
    }
}

/// The selection bar: where it is and its buttons.
pub fn sel_bar(me: &mut Pdf) -> Option<(R, Vec<(R, SelAct)>)> {
    let s = me.sel?;
    if me.drag.is_some() || me.mode != Mode::Select {
        return None;
    }
    let rects = me.selection_rects();
    if rects.is_empty() {
        return None;
    }
    let u = crate::union(&rects);
    let r = me.view.rect_to_screen(s.page, u);
    let acts = [SelAct::Highlight, SelAct::Underline, SelAct::Strike, SelAct::Comment, SelAct::Link, SelAct::Copy];
    let bw = acts.len() as f32 * (BTN + 2.0) + 10.0;
    let v = me.view.view();
    let x = (r.0 + r.2 / 2.0 - bw / 2.0).clamp(v.0 + 4.0, (v.0 + v.2 - bw - 4.0).max(v.0 + 4.0));
    let above = r.1 - BTN - 16.0;
    let y = if above >= v.1 + 4.0 { above } else { (r.1 + r.3 + 8.0).min(v.1 + v.3 - BTN - 12.0) };
    let bar = (x.round(), y.round(), bw, BTN + 8.0);
    let parts = acts.iter().enumerate().map(|(i, a)| ((bar.0 + 5.0 + i as f32 * (BTN + 2.0), bar.1 + 4.0, BTN, BTN), *a)).collect();
    Some((bar, parts))
}

/// The drawing bar (Save drawing, Discard) while strokes wait.
pub fn ink_bar(me: &Pdf) -> Option<(R, R, R)> {
    if me.mode != Mode::Draw || me.ink.is_empty() {
        return None;
    }
    let v = me.lay.pages;
    let keep = Button::new(t("plugin.pdf.draw.keep"), ButtonKind::Primary).icon(icons::check).size(13.0);
    let drop = Button::new(t("plugin.pdf.draw.discard"), ButtonKind::Secondary).icon(icons::close).size(13.0);
    let (kw, dw) = (keep.width(&me.text), drop.width(&me.text));
    let w = kw + dw + 24.0;
    let bar = ((v.0 + (v.2 - w) / 2.0).round(), v.1 + v.3 - 60.0, w, 46.0);
    Some((bar, (bar.0 + 8.0, bar.1 + 7.0, kw, 32.0), (bar.0 + 16.0 + kw, bar.1 + 7.0, dw, 32.0)))
}

/// One row of the Comments panel.
#[derive(Clone, Debug)]
pub enum PanelItem {
    Heading(String),
    /// A page mark (watermark, header and footer) with its Remove button.
    Mark(usize),
    /// A comment: index in the list, its text lines.
    Comment(usize, Vec<String>),
    Empty(Vec<String>),
}

const CARD_PAD: f32 = 10.0;
const LINE: f32 = 18.0;

/// The panel's rows with their heights, from the top of its content.
pub fn panel_items(me: &Pdf, w: f32) -> Vec<(f32, f32, PanelItem)> {
    let mut out = Vec::new();
    let Some(d) = &me.doc else { return out };
    let mut y = 8.0;
    let mut push = |h: f32, it: PanelItem, y: &mut f32| {
        out.push((*y, h, it));
        *y += h;
    };
    let wrap = |s: &str, max: f32, lines: usize| -> Vec<String> {
        let mut r = Vec::new();
        me.text.wrap(s, 13.0, Weight::Regular, max, &mut r);
        let mut v: Vec<String> = r.iter().filter_map(|&(a, b)| s.get(a..b)).map(|l| l.trim_end().to_string()).collect();
        if v.len() > lines {
            v.truncate(lines);
            if let Some(l) = v.last_mut() {
                l.push('…');
            }
        }
        v
    };
    for (i, _) in d.marks.iter().enumerate() {
        push(40.0, PanelItem::Mark(i), &mut y);
    }
    let Some(list) = &d.comments else { return out };
    if list.is_empty() {
        let lines = wrap(t("plugin.pdf.panel.empty"), w - 32.0, 6);
        let h = 24.0 + lines.len() as f32 * lite_ui::theme::line(LINE);
        push(h, PanelItem::Empty(lines), &mut y);
        return out;
    }
    let mut page = usize::MAX;
    for (i, cm) in list.iter().enumerate() {
        if cm.page != page {
            page = cm.page;
            push(30.0, PanelItem::Heading(i18n::tf("plugin.pdf.page.label", &[("page", &(page + 1).to_string())])), &mut y);
        }
        let body = cm.text.clone().unwrap_or_default();
        let lines = if body.trim().is_empty() { Vec::new() } else { wrap(body.trim(), w - 24.0 - 2.0 * CARD_PAD, 4) };
        let h = CARD_PAD + 18.0 + lines.len() as f32 * lite_ui::theme::line(LINE) + 6.0 + BTN + CARD_PAD + 8.0;
        push(h, PanelItem::Comment(i, lines), &mut y);
    }
    out
}

/// The buttons of a comment card at `r` (screen): edit, reply, delete.
pub fn card_buttons(r: R, can_edit: bool) -> Vec<(R, u8)> {
    let y = r.1 + r.3 - 8.0 - CARD_PAD - BTN;
    let mut x = r.0 + r.2 - CARD_PAD - BTN;
    let mut v = vec![((x, y, BTN, BTN), 2u8)];
    x -= BTN + 4.0;
    v.push(((x, y, BTN, BTN), 1));
    if can_edit {
        x -= BTN + 4.0;
        v.push(((x, y, BTN, BTN), 0));
    }
    v
}

impl Pdf {
    /// Places everything for the window's size and state, then repaints it all.
    pub fn relayout(&mut self, cx: &mut Cx<Self>) {
        let (w, h) = (self.w, self.h);
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let compact = compact::is_compact(w);
        self.lay.compact = compact;
        self.lay.parts.clear();
        self.lay.header = (0.0, 0.0, w, HEADER);
        let has = self.doc.is_some();
        let stacked = self.nav.is_stacked();
        // The columns beside the document (wide): thumbnails or bookmarks at the left,
        // the comments at the right.
        let side_w = if has && !compact && self.side_open { if self.side == Side::Outline { OUTLINE_W } else { SIDE_W } } else { 0.0 };
        let panel_w = if has && !stacked && self.panel_open { parts::details_w(w).unwrap_or(270.0).min(w * 0.45) } else { 0.0 };
        let right = w - panel_w;
        let by = top::CY - ICON / 2.0;
        // After the window controls (lite-ui's chrome), over the document.
        let x0 = chrome::inset(w).max(side_w + 12.0);
        let covered = stacked && self.nav.top() != Pane::Doc;
        self.lay.doc_btn = (x0, by, if covered { ICON } else { ICON + 8.0 }, ICON);
        self.lay.parts.push((self.lay.doc_btn, if covered { Hit::Back } else { Hit::DocMenu }));
        // The title takes what the bar leaves, at least a little.
        let title_min = if compact { 60.0 } else { 150.0 };
        let title_x = self.lay.doc_btn.0 + self.lay.doc_btn.2 + 8.0;
        let bar_x = title_x + title_min;
        let end = w - chrome::left(w);
        self.lay.bar = (bar_x, by, (end - bar_x).max(ICON), ICON);
        let (page, zoom) = (self.page_label.clone(), self.zoom_label.clone());
        let acts = actions(self, &page, &zoom);
        self.bar.layout(&self.text, &acts, self.lay.bar, compact);
        let bar_left = self.bar.area().map_or(end, |r| r.0);
        self.lay.title = (title_x, 0.0, (bar_left - 12.0 - title_x).max(0.0), HEADER);
        let mut y = HEADER;
        // The rail across the top when narrow.
        let strip_on = has && compact && self.side_open;
        self.lay.strip = (0.0, y, w, if strip_on { STRIP_H } else { 0.0 });
        y += self.lay.strip.3;
        // The find row.
        let mid = right - side_w;
        self.lay.find = (side_w, y, mid, if self.find.open && has { ROW } else { 0.0 });
        if self.lay.find.3 > 0.0 {
            let by = y + ((ROW - BTN) / 2.0).round();
            let mut x = right - 12.0 - BTN;
            for hit in [Hit::FindClose, Hit::FindNext, Hit::FindPrev] {
                self.lay.parts.push(((x, by, BTN, BTN), hit));
                x -= BTN + 4.0;
            }
            let count_w = if compact { 70.0 } else { 110.0 };
            let fx = side_w + 14.0;
            let fr = (fx, by - 1.0, (x + BTN - count_w - 8.0 - fx).max(80.0), top::FIELD_H);
            self.lay.parts.push((fr, Hit::FindField));
            if let Some(cl) = field::search_parts(fr, !self.find.field.is_empty()).clear {
                self.lay.parts.push((cl, Hit::FindClear));
            }
        }
        y += self.lay.find.3;
        // The tool row: the armed tool's hint, its options, Done.
        self.lay.mode = (side_w, y, mid, if self.mode != Mode::Select && has { ROW } else { 0.0 });
        if self.lay.mode.3 > 0.0 {
            let by = y + ((ROW - BTN) / 2.0).round();
            let done = Button::new(t("plugin.pdf.mode.done"), ButtonKind::Ghost).icon(icons::check).size(13.0);
            let dw = if compact { BTN } else { done.width(&self.text) };
            let mut x = right - 12.0 - dw;
            self.lay.parts.push(((x, by, dw, BTN), Hit::ModeDone));
            if matches!(self.mode, Mode::Draw | Mode::Shape) {
                for i in (0..COLORS.len()).rev() {
                    x -= 28.0;
                    self.lay.parts.push(((x, by + 4.0, 24.0, 24.0), Hit::Color(i)));
                }
                x -= 8.0;
            }
            if self.mode == Mode::Shape {
                x -= BTN;
                self.lay.parts.push(((x, by, BTN, BTN), Hit::ShapeOval));
                x -= BTN + 2.0;
                self.lay.parts.push(((x, by, BTN, BTN), Hit::ShapeBox));
            }
        }
        y += self.lay.mode.3;
        self.lay.body = (0.0, y, w, (h - y).max(0.0));
        let body = self.lay.body;
        self.lay.side = (0.0, COLUMN_TOP, side_w, (h - COLUMN_TOP).max(0.0));
        self.lay.panel = (right, COLUMN_TOP, panel_w, (h - COLUMN_TOP).max(0.0));
        if stacked {
            self.lay.panel = body;
            if self.nav.top() == Pane::Outline || self.nav.is_open(Pane::Outline) {
                self.lay.side = body;
            }
        }
        self.lay.pages = (side_w, body.1, (w - side_w - panel_w).max(0.0), body.3);
        if side_w > 0.0 {
            let tabs = (parts::SIDE_PAD, COLUMN_TOP, side_w - 2.0 * parts::SIDE_PAD, 34.0);
            self.lay.side_tabs = tabs;
            let half = tabs.2 / 2.0;
            self.lay.parts.push(((tabs.0, tabs.1, half, tabs.3), Hit::SideTab(Side::Pages)));
            self.lay.parts.push(((tabs.0 + half, tabs.1, half, tabs.3), Hit::SideTab(Side::Outline)));
        }
        // The page rail.
        if strip_on {
            self.strip.thumb = STRIP_THUMB;
            self.strip.set_view((0.0, self.lay.strip.1 + 4.0, w, STRIP_H - 8.0), true);
        } else {
            self.strip.thumb = render::THUMB_PX;
            let s = self.lay.side;
            self.strip.set_view((0.0, s.1 + TABS_H, side_w, (s.3 - TABS_H).max(0.0)), false);
        }
        self.outline_scroll.layout(self.outline_len() as f32 * OUTLINE_ROW + 16.0, (self.lay.side.3 - TABS_H).max(0.0));
        let ph: f32 = panel_items(self, self.lay.panel.2).iter().map(|(_, h, _)| *h).sum::<f32>() + 24.0;
        self.panel_scroll.layout(ph, (self.lay.panel.3 - TABS_H).max(0.0));
        // The pages.
        let keep = self.view.current();
        let was = self.view.view();
        self.view.set_view(self.lay.pages);
        if was.2 != self.lay.pages.2 && matches!(self.zoom, crate::Zoom::Width | crate::Zoom::Page) {
            self.apply_zoom(None);
            if self.view.current() != keep {
                self.view.go_to(keep, 0.0);
            }
        }
        // The empty window.
        if !has {
            let lines_h = self.empty.layout(&self.text, t("plugin.pdf.empty.noPdfsBody"), w.min(460.0));
            let (eh, row) = (lines_h + 72.0, theme::line(RECENT_H));
            let top = (body.1 + (body.3 - eh - self.recent.len().min(RECENTS) as f32 * row) * 0.4).max(body.1 + 16.0).round();
            self.lay.empty = ((w - w.min(460.0)) / 2.0, top, w.min(460.0), lines_h);
            let ob = Button::new(t("plugin.pdf.empty.import"), ButtonKind::Primary).icon(icons::folder_open);
            let bw = ob.width(&self.text);
            self.lay.parts.push((((w - bw) / 2.0, top + lines_h + 12.0, bw, 36.0), Hit::EmptyOpen));
            let rw = (w - 24.0).min(460.0);
            for i in 0..self.recent.len().min(RECENTS) {
                self.lay.parts.push((((w - rw) / 2.0, top + eh + i as f32 * row, rw, row), Hit::Recent(i)));
            }
        }
        if let Some(r) = self.toast.rect {
            let _ = r;
            self.toast.place(&self.text, w, h);
        }
        self.sync_page(cx);
        cx.mark(self.id);
    }

    pub fn outline_len(&self) -> usize {
        self.doc.as_ref().and_then(|d| d.outline.as_ref()).map_or(0, Vec::len)
    }
}

/// Paints the whole window inside the canvas' clip.
pub fn paint(me: &mut Pdf, cv: &mut Canvas) {
    let th = theme::current();
    let (w, h) = (me.w, me.h);
    glass::fill_window(cv, th.color("palette.panel"));
    let body = me.lay.body;
    if me.doc.is_none() {
        paint_empty(me, cv);
    } else if me.nav.is_stacked() {
        match me.nav.frame(body.2) {
            Frame::Still(p) => paint_pane(me, cv, p),
            Frame::Slide { under, over, dx } => {
                paint_pane(me, cv, under);
                panes::edge(cv, body, dx);
                cv.shifted(dx, 0.0, |cv| {
                    fill_rect(cv, body.0, body.1, body.2, body.3, th.color("palette.panel"));
                    paint_pane(me, cv, over);
                });
            }
        }
    } else {
        paint_pane(me, cv, Pane::Doc);
        if me.lay.side.2 > 0.0 {
            paint_side(me, cv);
        }
        if me.lay.panel.2 > 0.0 {
            paint_panel(me, cv);
        }
    }
    paint_header(me, cv);
    if me.lay.strip.3 > 0.0 {
        paint_strip(me, cv);
    }
    if me.lay.find.3 > 0.0 {
        paint_find(me, cv);
    }
    if me.lay.mode.3 > 0.0 {
        paint_mode(me, cv);
    }
    if let Some((bar, parts)) = sel_bar(me) {
        glass::card(cv, glass::Kind::Menu, bar, th.round(14.0), th.color("control.menu"));
        let fg = th.color("palette.text");
        for (r, a) in parts {
            let icon: IconFn = match a {
                SelAct::Highlight => icons::highlight,
                SelAct::Underline => icons::underline,
                SelAct::Strike => icons::strike,
                SelAct::Comment => icons::comment,
                SelAct::Link => icons::link,
                SelAct::Copy => icons::copy,
            };
            tool_button(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, BTN, icon, fg, me.fx.get(Hit::SelAct(a)));
        }
    }
    if let Some((bar, keep, drop)) = ink_bar(me) {
        glass::card(cv, glass::Kind::Menu, bar, th.round(16.0), th.color("control.menu"));
        Button::new(t("plugin.pdf.draw.keep"), ButtonKind::Primary).icon(icons::check).size(13.0).paint(cv, &mut me.text, keep, me.fx.get(Hit::InkSave));
        Button::new(t("plugin.pdf.draw.discard"), ButtonKind::Secondary).icon(icons::close).size(13.0).paint(cv, &mut me.text, drop, me.fx.get(Hit::InkDiscard));
    }
    // Popups, last.
    if me.bar.menu_open() {
        let (page, zoom) = (me.page_label.clone(), me.zoom_label.clone());
        let acts = actions(me, &page, &zoom);
        let fx = &me.fx;
        me.bar.paint_menu(cv, &mut me.text, &acts, |i| fx.get(Hit::MoreRow(i as u8)));
    }
    if let Some((m, _)) = &me.menu {
        m.paint(cv, &mut me.text);
    }
    match &me.dialog {
        Some(Dialog::Confirm(c, _)) => c.paint(cv, &mut me.text, (0.0, 0.0, w, h), [0.0, 0.0]),
        Some(Dialog::Prompt(p, _)) => p.paint(cv, &mut me.text, (0.0, 0.0, w, h), [0.0, 0.0]),
        Some(Dialog::Form(f, _)) => f.paint(cv, &mut me.text, (0.0, 0.0, w, h), |_| 0.0),
        None => {}
    }
    if let Some((fc, _)) = &mut me.chooser {
        fc.paint(cv, &mut me.text);
    }
    me.toast.paint(cv, &mut me.text);
}

fn paint_header(me: &mut Pdf, cv: &mut Canvas) {
    let r = me.lay.header;
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
    // Over the document's ground; the comments' column keeps its own.
    let covered = me.nav.is_stacked() && me.nav.top() != Pane::Doc;
    if me.doc.is_some() && !covered {
        let (x0, x1) = if me.nav.is_stacked() { (0.0, me.w) } else { (me.lay.side.2, me.w - me.lay.panel.2) };
        fill_rect(cv, x0, 0.0, x1 - x0, HEADER, ground());
    }
    let d = me.lay.doc_btn;
    if covered {
        panes::back_button(cv, d.0 + d.2 / 2.0, d.1 + d.3 / 2.0, me.fx.get(Hit::Back));
    } else {
        icon_button(cv, d.0 + d.2 / 2.0, d.1 + d.3 / 2.0, ICON, me.fx.get(Hit::DocMenu));
        icons::doc(cv, d.0 + d.2 / 2.0 - 5.0, d.1 + d.3 / 2.0, 20.0, fg);
        lite_ui::icons::chevron_down(cv, d.0 + d.2 - 9.0, d.1 + d.3 / 2.0 + 1.0, 11.0, muted);
    }
    let tr = me.lay.title;
    let base = baseline(tr.1, tr.3, 15.0);
    let mut x = tr.0;
    if let Some((_, since)) = &me.busy {
        feedback::spinner(cv, x + 9.0, tr.1 + tr.3 / 2.0, 16.0, feedback::spinner_angle(since.elapsed()), th.color("palette.accent"));
        x += 24.0;
    }
    let title = match (&me.doc, &me.loading) {
        // The page under Back says its own name.
        _ if covered => String::new(),
        (Some(doc), _) => crate::store::title_of(&doc.path),
        (None, Some((p, _, _))) => crate::store::title_of(p),
        _ => "PDF".to_string(),
    };
    let dirty = me.doc.as_ref().is_some_and(|d| d.dirty());
    let room = (tr.0 + tr.2 - x - if dirty { 14.0 } else { 0.0 }).max(0.0);
    let end = me.text.draw_fit(cv, &title, x, base, 15.0, Weight::Bold, fg, room);
    if dirty && !covered {
        lite_ui::canvas::fill_circle(cv, end + 8.0, base - 5.0, 3.5, th.color("palette.accent"));
    }
    let (page, zoom) = (me.page_label.clone(), me.zoom_label.clone());
    let acts = actions(me, &page, &zoom);
    let fx = &me.fx;
    me.bar.paint(cv, &mut me.text, &acts, |a| fx.get(Hit::Act(a)), fx.get(Hit::More));
}

/// The calm ground the pages lie on: a shade beside the window's, with no color.
fn ground() -> Color {
    let th = theme::current();
    lite_ui::color::over(th.color("palette.panel"), th.color("palette.soft"))
}

fn paint_empty(me: &mut Pdf, cv: &mut Canvas) {
    let th = theme::current();
    let body = me.lay.body;
    if let Some((p, since, _)) = &me.loading {
        let (cx_, cy_) = (body.0 + body.2 / 2.0, body.1 + body.3 / 2.0);
        feedback::spinner(cv, cx_, cy_ - 14.0, 26.0, feedback::spinner_angle(since.elapsed()), th.color("palette.accent"));
        let name = crate::store::title_of(p);
        me.text.draw_center(cv, &name, cx_, cy_ + 26.0, 13.0, Weight::Regular, th.color("palette.muted"));
        return;
    }
    let er = me.lay.empty;
    let title = if me.error.is_some() { t("plugin.pdf.toast.openFailed") } else { t("plugin.pdf.empty.noPdfs") };
    me.empty.paint(cv, &mut me.text, (er.0, er.1, er.2, er.3), icons::app, title, t("plugin.pdf.empty.noPdfsBody"));
    let parts = me.lay.parts.clone();
    for (r, hit) in parts {
        match hit {
            Hit::EmptyOpen => {
                Button::new(t("plugin.pdf.empty.import"), ButtonKind::Primary).icon(icons::folder_open).paint(cv, &mut me.text, r, me.fx.get(hit));
            }
            Hit::Recent(i) => {
                let Some(rec) = me.recent.get(i) else { continue };
                data::row_ground(cv, r, false, me.fx.get(hit));
                icons::app(cv, r.0 + 24.0, r.1 + r.3 / 2.0, 22.0, th.color("palette.muted"));
                let sub = rec.path.parent().map(|p| lite_ui::filechooser::tilde(p, &crate::store::home())).unwrap_or_default();
                parts::row_text(cv, &mut me.text, r, r.0 + 48.0, r.2 - 48.0 - parts::ROW_PAD, &rec.title, &sub, false);
            }
            _ => {}
        }
    }
}

fn paint_pane(me: &mut Pdf, cv: &mut Canvas, p: Pane) {
    match p {
        Pane::Doc => paint_pages(me, cv),
        Pane::Comments => paint_panel(me, cv),
        Pane::Outline => {
            let s = me.lay.side;
            fill_rect(cv, s.0, s.1, s.2, s.3, c("palette.panel"));
            paint_outline(me, cv, s);
        }
    }
}

fn paint_side(me: &mut Pdf, cv: &mut Canvas) {
    let s = me.lay.side;
    if !cv.visible(s.0, 0.0, s.2, me.h) {
        return;
    }
    parts::side_ground(cv, (s.0, 0.0, s.2, me.h));
    let tabs = me.lay.side_tabs;
    let sel = if me.side == Side::Pages { 0 } else { 1 };
    let fx = &me.fx;
    widgets::segmented(cv, &mut me.text, tabs, &[t("plugin.pdf.rail.pages"), t("plugin.pdf.outline.title")], sel, |i| fx.get(Hit::SideTab(if i == 0 { Side::Pages } else { Side::Outline })));
    if me.side == Side::Pages {
        paint_thumbs(me, cv);
    } else {
        paint_outline(me, cv, s);
    }
}

fn paint_thumbs(me: &mut Pdf, cv: &mut Canvas) {
    let fx = &me.fx;
    let render = &mut me.render;
    let stale = &me.stale;
    let muted = c("palette.faint");
    me.strip.paint(
        cv,
        &mut me.text,
        |i| fx.get(Hit::Thumb(i)),
        |cv, i, r| {
            let pm = render.get(RKey::Thumb(i)).or_else(|| stale.get(&RKey::Thumb(i)).cloned());
            match pm {
                Some(pm) if (pm.width() as f32 - r.2).abs() <= 1.0 && (pm.height() as f32 - r.3).abs() <= 1.0 => pages::blit(cv, pm.as_ref().as_ref(), r.0, r.1, r),
                Some(pm) => pages::blit_scaled(cv, pm.as_ref().as_ref(), r, r),
                None => fill_rect(cv, r.0 + r.2 * 0.2, r.1 + r.3 * 0.2, r.2 * 0.6, 2.0, fade(muted, 0.5)),
            }
        },
    );
}

fn paint_strip(me: &mut Pdf, cv: &mut Canvas) {
    let s = me.lay.strip;
    if !cv.visible(s.0, s.1, s.2, s.3) {
        return;
    }
    fill_rect(cv, s.0, s.1, s.2, s.3, ground());
    paint_thumbs(me, cv);
}

fn paint_outline(me: &mut Pdf, cv: &mut Canvas, s: R) {
    let th = theme::current();
    let area = (s.0, s.1 + TABS_H, s.2 - 1.0, (s.3 - TABS_H).max(0.0));
    let rows = me.doc.as_ref().and_then(|d| d.outline.clone());
    let off = me.outline_scroll.offset();
    let cur = me.view.current();
    if me.nav.is_stacked() {
        media::heading(cv, &mut me.text, s.0 + 20.0, s.1 + 26.0, t("plugin.pdf.outline.title"), s.2 - 40.0);
    }
    let fx = &me.fx;
    let text = &mut me.text;
    clipped(cv, area, |cv| {
        let Some(rows) = rows else {
            feedback::spinner(cv, area.0 + area.2 / 2.0, area.1 + 30.0, 20.0, 0.0, th.color("palette.faint"));
            return;
        };
        if rows.is_empty() {
            text.draw_center(cv, t("plugin.pdf.outline.empty"), area.0 + area.2 / 2.0, area.1 + 30.0, 13.0, Weight::Regular, th.color("palette.muted"));
            return;
        }
        let first = (off / OUTLINE_ROW) as usize;
        let last = ((off + area.3) / OUTLINE_ROW) as usize + 1;
        // The bookmark for the page being read.
        let here = rows.iter().rposition(|r| r.page.is_some_and(|p| p <= cur));
        for (i, row) in rows.iter().enumerate().take(last.min(rows.len())).skip(first) {
            let r = (area.0 + parts::SIDE_PAD, area.1 + 8.0 + i as f32 * OUTLINE_ROW - off, area.2 + 1.0 - 2.0 * parts::SIDE_PAD, OUTLINE_ROW);
            data::row_ground(cv, r, here == Some(i), fx.get(Hit::Row(i)));
            let base = baseline(r.1, r.3, 13.5);
            let x = r.0 + parts::ROW_PAD + row.depth.min(6) as f32 * 12.0;
            let weight = if row.bold || row.depth == 0 { Weight::Medium } else { Weight::Regular };
            let num = row.page.map(|p| (p + 1).to_string()).unwrap_or_default();
            let nw = text.width(&num, parts::SMALL, Weight::Regular);
            text.draw_fit(cv, &row.title, x, base, 13.5, weight, th.color("palette.text"), (r.0 + r.2 - x - nw - 20.0).max(10.0));
            text.draw_right(cv, &num, r.0 + r.2 - parts::ROW_PAD, base, parts::SMALL, Weight::Regular, th.color("palette.muted"));
        }
    });
    me.outline_scroll.paint_bar(cv, area);
}

fn paint_panel(me: &mut Pdf, cv: &mut Canvas) {
    let p = me.lay.panel;
    if !cv.visible(p.0, p.1, p.2, p.3) {
        return;
    }
    let th = theme::current();
    let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
    let pad = if me.nav.is_stacked() { 20.0 } else { parts::DETAILS_PAD };
    let n = me.doc.as_ref().and_then(|d| d.comments.as_ref()).map_or(0, Vec::len);
    media::heading(cv, &mut me.text, p.0 + pad, p.1 + 26.0, t("plugin.pdf.toolbar.comments"), p.2 - 2.0 * pad);
    if n > 0 {
        let label = i18n::tp("plugin.pdf.panel.count", n as i64, &[("count", &n.to_string())]);
        me.text.draw_right(cv, &label, p.0 + p.2 - pad, p.1 + 26.0, parts::SMALL, Weight::Regular, muted);
    }
    let area = (p.0 + 1.0, p.1 + TABS_H, p.2 - 1.0, (p.3 - TABS_H).max(0.0));
    let items = panel_items(me, p.2);
    let off = me.panel_scroll.offset();
    let marks = me.doc.as_ref().map(|d| d.marks.clone()).unwrap_or_default();
    let comments = me.doc.as_ref().and_then(|d| d.comments.clone()).unwrap_or_default();
    let focus = me.focus_comment;
    let fx = &me.fx;
    let text = &mut me.text;
    clipped(cv, area, |cv| {
        for (y, h, it) in &items {
            let r = (area.0 + 12.0, area.1 + y - off, area.2 - 24.0, *h);
            if r.1 > area.1 + area.3 || r.1 + r.3 < area.1 {
                continue;
            }
            match it {
                PanelItem::Heading(s) => {
                    text.draw_fit(cv, s, r.0 + 4.0, r.1 + 20.0, parts::SMALL, Weight::Medium, muted, r.2 - 8.0);
                }
                PanelItem::Empty(lines) => {
                    for (k, l) in lines.iter().enumerate() {
                        text.draw(cv, l, r.0 + 4.0, r.1 + 18.0 + k as f32 * lite_ui::theme::line(LINE), 13.0, Weight::Regular, muted);
                    }
                }
                PanelItem::Mark(i) => {
                    let label = match marks.get(*i).map(String::as_str) {
                        Some("watermark") => t("plugin.pdf.panel.watermark"),
                        Some("header_footer") => t("plugin.pdf.panel.headerFooter"),
                        Some(other) => other,
                        None => "",
                    };
                    parts::tile(cv, (r.0, r.1, r.2, r.3 - 6.0));
                    text.draw(cv, label, r.0 + 12.0, r.1 + 22.0, 13.0, Weight::Medium, fg);
                    let b = (r.0 + r.2 - 6.0 - BTN, r.1 + 1.0, BTN, BTN);
                    tool_button(cv, b.0 + BTN / 2.0, b.1 + BTN / 2.0, BTN, icons::trash, muted, fx.get(Hit::MarkRemove(*i)));
                }
                PanelItem::Comment(i, lines) => {
                    let Some(cm) = comments.get(*i) else { continue };
                    let card = (r.0, r.1, r.2, r.3 - 8.0);
                    parts::tile(cv, card);
                    if focus == Some(*i) {
                        lite_ui::canvas::fill_ring(cv, (card.0 - 1.0, card.1 - 1.0, card.2 + 2.0, card.3 + 2.0, th.round(17.0)), (card.0 + 1.0, card.1 + 1.0, card.2 - 2.0, card.3 - 2.0, th.round(15.0)), th.color("palette.accent"));
                    }
                    data::row_hover(cv, card, fx.get(Hit::Comment(*i)));
                    let dot = cm.color.map(rgb).unwrap_or(th.color("palette.accent"));
                    lite_ui::canvas::fill_circle(cv, card.0 + CARD_PAD + 5.0, card.1 + CARD_PAD + 8.0, 5.0, dot);
                    let kind = crate::kind_label(&cm.kind.to_ascii_lowercase());
                    let who = cm.author.clone().unwrap_or_default();
                    let head = if who.is_empty() { kind } else { format!("{kind} · {who}") };
                    text.draw_fit(cv, &head, card.0 + CARD_PAD + 16.0, card.1 + CARD_PAD + 13.0, 12.5, Weight::Medium, fg, card.2 - 2.0 * CARD_PAD - 16.0);
                    for (k, l) in lines.iter().enumerate() {
                        text.draw(cv, l, card.0 + CARD_PAD, card.1 + CARD_PAD + 18.0 + 14.0 + k as f32 * lite_ui::theme::line(LINE), 13.0, Weight::Regular, fg);
                    }
                    let can_edit = cm.parent.is_none();
                    for (b, k) in card_buttons(r, can_edit) {
                        let (icon, hit): (IconFn, Hit) = match k {
                            0 => (icons::pencil, Hit::CommentEdit(*i)),
                            1 => (icons::reply, Hit::CommentReply(*i)),
                            _ => (icons::trash, Hit::CommentDelete(*i)),
                        };
                        tool_button(cv, b.0 + BTN / 2.0, b.1 + BTN / 2.0, BTN, icon, muted, fx.get(hit));
                    }
                }
            }
        }
    });
    me.panel_scroll.paint_bar(cv, area);
}

fn paint_find(me: &mut Pdf, cv: &mut Canvas) {
    let r = me.lay.find;
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    fill_rect(cv, r.0, r.1, r.2, r.3, ground());
    let parts = me.lay.parts.clone();
    let muted = th.color("palette.muted");
    for (pr, hit) in parts {
        match hit {
            Hit::FindField => {
                field::search_bar(cv, &mut me.text, pr, &me.find.field, t("plugin.pdf.search.placeholder"), me.fx.get(hit), me.fx.get(Hit::FindClear));
                let s = &me.find.search;
                let count = if !s.active() {
                    String::new()
                } else if s.hits.is_empty() {
                    if s.running() { "…".to_string() } else { t("plugin.pdf.search.none").to_string() }
                } else {
                    let base = i18n::tf("plugin.pdf.search.count", &[("n", &(s.current.unwrap_or(0) + 1).to_string()), ("total", &s.hits.len().to_string())]);
                    if s.running() { format!("{base}…") } else { base }
                };
                me.text.draw(cv, &count, pr.0 + pr.2 + 10.0, pr.1 + pr.3 / 2.0 + 4.5, 12.5, Weight::Regular, muted);
            }
            Hit::FindPrev => tool_button(cv, pr.0 + BTN / 2.0, pr.1 + BTN / 2.0, BTN, icons::chevron_up, th.color("palette.text"), me.fx.get(hit)),
            Hit::FindNext => tool_button(cv, pr.0 + BTN / 2.0, pr.1 + BTN / 2.0, BTN, icons::chevron_down, th.color("palette.text"), me.fx.get(hit)),
            Hit::FindClose => tool_button(cv, pr.0 + BTN / 2.0, pr.1 + BTN / 2.0, BTN, icons::close, muted, me.fx.get(hit)),
            _ => {}
        }
    }
}

fn paint_mode(me: &mut Pdf, cv: &mut Canvas) {
    let r = me.lay.mode;
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    fill_rect(cv, r.0, r.1, r.2, r.3, ground());
    let hint = match me.mode {
        Mode::Note => t("plugin.pdf.mode.noteHint"),
        Mode::Text => t("plugin.pdf.mode.textHint"),
        Mode::Draw => t("plugin.pdf.mode.drawHint"),
        Mode::Shape => t("plugin.pdf.mode.shapeHint"),
        Mode::Link => t("plugin.pdf.mode.linkHint"),
        Mode::Select => "",
    };
    let parts = me.lay.parts.clone();
    let left = parts.iter().filter(|(_, h)| matches!(h, Hit::ModeDone | Hit::Color(_) | Hit::ShapeBox | Hit::ShapeOval)).map(|(p, _)| p.0).fold(r.0 + r.2, f32::min);
    let x = r.0 + 20.0;
    me.text.draw_fit(cv, hint, x, baseline(r.1, r.3, 14.0), 14.0, Weight::Regular, th.color("palette.muted"), (left - 10.0 - x).max(0.0));
    for (pr, hit) in parts {
        match hit {
            Hit::ModeDone => {
                let b = Button::new(t("plugin.pdf.mode.done"), ButtonKind::Ghost).icon(icons::check).size(13.0);
                if me.lay.compact {
                    tool_button(cv, pr.0 + BTN / 2.0, pr.1 + BTN / 2.0, BTN, icons::check, th.color("palette.text"), me.fx.get(hit));
                } else {
                    b.paint(cv, &mut me.text, pr, me.fx.get(hit));
                }
            }
            Hit::Color(i) => {
                let col = rgb(COLORS[i]);
                if i == me.color {
                    lite_ui::canvas::fill_circle(cv, pr.0 + pr.2 / 2.0, pr.1 + pr.3 / 2.0, 12.0, th.color("palette.accent"));
                }
                lite_ui::canvas::fill_circle(cv, pr.0 + pr.2 / 2.0, pr.1 + pr.3 / 2.0, 9.0, col);
            }
            Hit::ShapeBox | Hit::ShapeOval => {
                let on = (hit == Hit::ShapeOval) == me.oval;
                if on {
                    fill_rrect(cv, pr.0, pr.1, pr.2, pr.3, 8.0, th.color("control.accent_soft"));
                }
                let icon: IconFn = if hit == Hit::ShapeOval { icons::oval } else { icons::shape };
                tool_button(cv, pr.0 + BTN / 2.0, pr.1 + BTN / 2.0, BTN, icon, th.color("palette.text"), me.fx.get(hit));
            }
            _ => {}
        }
    }
}

/// The pages and what lies over them.
fn paint_pages(me: &mut Pdf, cv: &mut Canvas) {
    let v = me.lay.pages;
    if !me.view.shows(cv) {
        return;
    }
    let th = theme::current();
    fill_rect(cv, v.0, v.1, v.2, v.3, ground());
    let Some(d) = &me.doc else { return };
    let z = me.view.zoom();
    let sk = render::scale_key(z);
    let render = &mut me.render;
    let stale = &me.stale;
    let pages_info = &d.pages;
    let search = &me.find.search;
    let accent = th.color("palette.accent");
    let faint = th.color("palette.faint");
    let view = &me.view;
    let sel = me.sel;
    let drag = me.drag.clone();
    let ink = (me.mode == Mode::Draw && !me.ink.is_empty()).then(|| (me.ink_page, me.ink.clone()));
    let ink_color = rgb(COLORS[me.color]);
    let focus_rect = me.focus_comment.and_then(|i| d.comments.as_ref()?.get(i).map(|c| (c.page, d.view_rect(c.page, [c.rect[0], c.rect[1], c.rect[2], c.rect[3]]))));
    view.paint(cv, |cv, i, r| {
        let p = &pages_info[i];
        let sharp = render.get(RKey::Page(i, sk));
        if let Some(pm) = sharp {
            // A picture may be a pixel taller than its page: not over the gap.
            if let Some(c) = cut(r, v) {
                pages::blit(cv, pm.as_ref().as_ref(), r.0, r.1, c);
            }
        } else {
            // A stand-in: the old picture after an edit, else the thumbnail (or
            // the page at another zoom), stretched; then any sharp tiles over it.
            let stand = stale.get(&RKey::Page(i, sk)).cloned().or_else(|| render.any_of(i)).or_else(|| stale.get(&RKey::Thumb(i)).cloned());
            match stand {
                Some(pm) => pages::blit_scaled(cv, pm.as_ref().as_ref(), r, v),
                None => fill_cut(cv, (r.0 + r.2 * 0.1, r.1 + r.3 * 0.08, r.2 * 0.5, 3.0), v, fade(faint, 0.6)),
            }
            if render::tiled(p.width, p.height, z) {
                let vis_r = (v.0 - r.0, v.1 - r.1, v.2, v.3);
                for (col, row, tile) in render::tiles_in(p.width, p.height, z, vis_r) {
                    if let Some(pm) = render.get(RKey::Tile(i, sk, col, row)) {
                        pages::blit(cv, pm.as_ref().as_ref(), r.0 + tile.x as f32, r.1 + tile.y as f32, v);
                    }
                }
            }
            if render.failed(RKey::Page(i, sk)) {
                icons::warning(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 28.0, faint);
            }
        }
        // Find matches.
        for (k, m) in search.on_page(i) {
            let col = if search.current == Some(k) { rgba(255, 140, 0, 0.45) } else { rgba(255, 214, 0, 0.38) };
            for q in &m.rects {
                fill_cut(cv, view.rect_to_screen(i, *q), v, col);
            }
        }
        // The selection.
        if let Some(s) = sel.filter(|s| s.page == i) {
            if let Some(tx) = render.text(i) {
                for q in tx.line_rects(s.range()) {
                    fill_cut(cv, view.rect_to_screen(i, q), v, fade(accent, 0.3));
                }
            }
        }
        // The comment the panel points at.
        if let Some((pg, q)) = focus_rect {
            if pg == i {
                frame_cut(cv, lite_ui::geom::inflate(view.rect_to_screen(i, q), 3.0), v, accent, 2.0);
            }
        }
        // A shape or link being dragged.
        if let Some(crate::Drag::Rect { page, from, to }) = &drag {
            if *page == i {
                let q = view.rect_to_screen(i, [from.0, from.1, to.0, to.1]);
                frame_cut(cv, q, v, ink_color, 2.0);
            }
        }
        // Strokes being drawn.
        if let Some((pg, strokes)) = &ink {
            if *pg == i {
                if let Some(clip) = cut(r, v) {
                    clipped(cv, clip, |cv| {
                        let mut pb = PathBuilder::new();
                        for s in strokes {
                            for (k, pt) in s.iter().enumerate() {
                                let (x, y) = view.to_screen(i, pt[0], pt[1]);
                                if k == 0 {
                                    pb.move_to(x, y);
                                } else {
                                    pb.line_to(x, y);
                                }
                            }
                        }
                        if let Some(path) = pb.finish() {
                            let stroke = Stroke { width: 2.0 * z.max(0.5), line_cap: lite_ui::tiny_skia::LineCap::Round, line_join: lite_ui::tiny_skia::LineJoin::Round, ..Stroke::default() };
                            cv.stroke_path(&path, &lite_ui::canvas::paint(ink_color), &stroke, Transform::identity(), None);
                        }
                    });
                }
            }
        }
    });
    me.view.paint_bar(cv);
}

/// A frame `w` px wide around `r`, cut to `clip`.
fn frame_cut(cv: &mut Canvas, r: R, clip: R, color: Color, w: f32) {
    fill_cut(cv, (r.0, r.1, r.2, w), clip, color);
    fill_cut(cv, (r.0, r.1 + r.3 - w, r.2, w), clip, color);
    fill_cut(cv, (r.0, r.1, w, r.3), clip, color);
    fill_cut(cv, (r.0 + r.2 - w, r.1, w, r.3), clip, color);
}
