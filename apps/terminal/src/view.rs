//! Layout and painting of a Terminal window: the tabs in the header beside
//! the window controls and the `⋯` menu button, the find bar, the panes of
//! the shown tab (a frame on the focused one when the tab is split), the
//! status line (shell, folder, size), then the menu, dialogs and the toast.
//! Under 700 px (compact) the status line and the find bar's options go.

use lite_terminal_core::panes;
use lite_ui::button::tool_button;
use lite_ui::canvas::fill_rect;
use lite_ui::color::fade;
use lite_ui::compact;
use lite_ui::data;
use lite_ui::field;
use lite_ui::geom::inside;
use lite_ui::icons::{self, IconFn};
use lite_ui::tabs::{StripHit, STRIP_H};
use lite_ui::text::Weight;
use lite_ui::tiny_skia::Color;
use lite_ui::{i18n, theme, Canvas, R};

use crate::render::{self, Overlay, GUTTER};
use crate::{t, Dialog, Hit, Main, Win};

pub const HEADER: f32 = 44.0;
pub const FIND_ROW: f32 = 44.0;
pub const STATUS: f32 = 24.0;
const BTN: f32 = 32.0;
/// The frame around panes of a split tab.
const FRAME: f32 = 2.0;
const CHIPS: [&str; 2] = ["Aa", ".*"];

fn c(key: &str) -> Color {
    theme::current().color(key)
}

/// Places everything in window `wi` and sizes its terminals.
pub fn layout(me: &mut Main, wi: usize) {
    let labels: Vec<String> = me.wins[wi].tabs.iter().map(|t| me.tab_label(t)).collect();
    let cells = me.cells;
    let Main { wins, text, panes: all, .. } = me;
    let win = &mut wins[wi];
    let (w, h) = (win.w, win.h);
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let l = &mut win.lay;
    l.compact = compact::is_compact(w);
    l.parts.clear();
    // The window controls come first (lite-ui's chrome), then the tabs, the menu.
    let more = (w - 6.0 - BTN, ((HEADER - BTN) / 2.0).round(), BTN, BTN);
    let left = lite_ui::chrome::INSET - 4.0;
    l.strip = (left, ((HEADER - STRIP_H) / 2.0).round(), (more.0 - 4.0 - left).max(40.0), STRIP_H);
    win.strip.layout(text, l.strip, labels.iter().map(|s| (s.as_str(), false)), win.active, true);
    for (r, p) in win.strip.parts() {
        l.parts.push((
            r,
            match p {
                StripHit::Tab(i) => Hit::Tab(i),
                StripHit::Close(i) => Hit::TabClose(i),
                StripHit::Add => Hit::TabAdd,
            },
        ));
    }
    l.parts.push((more, Hit::More));
    let mut y = HEADER;
    l.find = (0.0, 0.0, 0.0, 0.0);
    if win.find.open {
        l.find = (0.0, y, w, FIND_ROW);
        let by = y + ((FIND_ROW - BTN) / 2.0).round();
        let close = (w - 6.0 - BTN, by, BTN, BTN);
        let next = (close.0 - BTN, by, BTN, BTN);
        let prev = (next.0 - BTN, by, BTN, BTN);
        // Room for "12 of 345" before the arrows.
        let count_w = if l.compact { 64.0 } else { 96.0 };
        let chips_w = if l.compact { 0.0 } else { 2.0 * 40.0 + 8.0 };
        let fw = (prev.0 - count_w - chips_w - 16.0).clamp(80.0, 380.0);
        let fy = y + ((FIND_ROW - field::SEARCH_H) / 2.0).round();
        l.parts.push(((10.0, fy, fw, field::SEARCH_H), Hit::Search));
        if let Some(clear) = field::search_parts((10.0, fy, fw, field::SEARCH_H), !win.find.field.is_empty()).clear {
            l.parts.push((clear, Hit::SearchClear));
        }
        if !l.compact {
            let cx = 10.0 + fw + 8.0;
            l.parts.push(((cx, fy + 3.0, 36.0, 28.0), Hit::Case));
            l.parts.push(((cx + 40.0, fy + 3.0, 36.0, 28.0), Hit::Regex));
        }
        l.parts.push((prev, Hit::Prev));
        l.parts.push((next, Hit::Next));
        l.parts.push((close, Hit::FindClose));
        y += FIND_ROW;
    }
    let status_h = if l.compact { 0.0 } else { STATUS };
    l.status = (0.0, h - status_h, w, status_h);
    l.body = (0.0, y, w, (h - y - status_h).max(0.0));
    // Every tab's panes get their size, the hidden ones too, so a program
    // in a background tab draws for the size it will be shown at.
    let mut rects = Vec::new();
    for (ti, tab) in win.tabs.iter().enumerate() {
        let split = !matches!(tab.layout, panes::Layout::Pane(_));
        if ti == win.active {
            l.split = split;
        }
        let area = if split { inset(l.body, FRAME) } else { l.body };
        rects.clear();
        tab.layout.rects(area, &mut rects);
        for &(id, r) in &rects {
            let inner = if split { inset(r, FRAME) } else { r };
            if let Some(p) = all.iter_mut().find(|p| p.id == id) {
                let (cols, rows) = cells.fit(inner.2 - GUTTER, inner.3);
                p.rect = if ti == win.active { inner } else { (0.0, 0.0, 0.0, 0.0) };
                p.resize(cols, rows);
            }
        }
    }
}

fn inset(r: R, d: f32) -> R {
    (r.0 + d, r.1 + d, (r.2 - 2.0 * d).max(0.0), (r.3 - 2.0 * d).max(0.0))
}

/// Where a hit part is, to repaint its hover.
pub fn rect_of(w: &Win, h: Hit) -> Option<R> {
    w.lay.parts.iter().find(|(_, x)| *x == h).map(|(r, _)| *r)
}

fn part(w: &Win, h: Hit) -> R {
    rect_of(w, h).unwrap_or((0.0, 0.0, 0.0, 0.0))
}

fn tool(cv: &mut Canvas, r: R, icon: IconFn, color: Color, hover: f32) {
    tool_button(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, BTN, icon, color, hover);
}

pub fn paint(me: &mut Main, wi: usize, cv: &mut Canvas) {
    let panel = c("palette.panel");
    let line = c("control.separator");
    let (w, h) = (me.wins[wi].w, me.wins[wi].h);
    let lay_body = me.wins[wi].lay.body;
    if cv.visible(0.0, 0.0, w, HEADER) {
        fill_rect(cv, 0.0, 0.0, w, HEADER, panel);
        let win = &me.wins[wi];
        let fx = &win.fx;
        let hover = |p: StripHit| match p {
            StripHit::Tab(i) => fx.get(Hit::Tab(i)),
            StripHit::Close(i) => fx.get(Hit::TabClose(i)),
            StripHit::Add => fx.get(Hit::TabAdd),
        };
        win.strip.paint(cv, &mut me.text, win.active, hover);
        tool(cv, part(win, Hit::More), icons::more, c("palette.muted"), fx.get(Hit::More));
        fill_rect(cv, 0.0, HEADER - 1.0, w, 1.0, line);
    }
    let f = me.wins[wi].lay.find;
    if f.3 > 0.0 && cv.visible(f.0, f.1, f.2, f.3) {
        paint_find(me, wi, cv);
    }
    paint_panes(me, wi, cv, lay_body);
    let s = me.wins[wi].lay.status;
    if s.3 > 0.0 && cv.visible(s.0, s.1, s.2, s.3) {
        paint_status(me, wi, cv);
    }
    // Menus, dialogs, the toast.
    let win = &me.wins[wi];
    let p = win.pointer;
    if let Some((m, _)) = &win.menu {
        m.paint(cv, &mut me.text);
    }
    let hv = |r: R| if inside(r, p.0, p.1) { 1.0 } else { 0.0 };
    let full = (0.0, 0.0, w, h);
    match &win.dialog {
        Some(Dialog::Confirm(d, _)) => d.paint(cv, &mut me.text, full, [hv(d.cancel_r), hv(d.ok_r)]),
        Some(Dialog::Command(f, ..)) => {
            let parts = f.parts();
            f.paint(cv, &mut me.text, full, |k| parts.iter().find(|(_, x)| *x == k).map_or(0.0, |(r, _)| hv(*r)))
        }
        None => {}
    }
    win.toast.paint(cv, &mut me.text);
}

fn paint_find(me: &mut Main, wi: usize, cv: &mut Canvas) {
    let win = &me.wins[wi];
    let f = win.lay.find;
    let muted = c("palette.muted");
    fill_rect(cv, f.0, f.1, f.2, f.3, c("palette.panel"));
    fill_rect(cv, 0.0, f.1 + f.3 - 1.0, f.2, 1.0, c("control.separator"));
    let fx = &win.fx;
    let fr = part(win, Hit::Search);
    field::search_bar(cv, &mut me.text, fr, &win.find.field, t("plugin.terminal.find.placeholder"), fx.get(Hit::Search), fx.get(Hit::SearchClear));
    if win.find.error {
        let d = c("palette.danger");
        let (x, y, w, h) = fr;
        lite_ui::canvas::fill_ring(cv, (x, y, w, h, h / 2.0), (x + 1.0, y + 1.0, w - 2.0, h - 2.0, h / 2.0 - 1.0), d);
    }
    if !win.lay.compact {
        for (i, (hit, on)) in [(Hit::Case, win.find.case), (Hit::Regex, win.find.regex)].into_iter().enumerate() {
            data::chip(cv, &mut me.text, part(win, hit), CHIPS[i], None, on, fx.get(hit), None);
        }
    }
    // "3 of 12" or "No matches", right before the arrows.
    let current = win.focus().and_then(|p| me.panes.iter().find(|q| q.id == p)).and_then(|p| p.current);
    let count = if win.find.field.is_empty() {
        String::new()
    } else if win.find.count == 0 {
        t("plugin.terminal.find.none").to_string()
    } else {
        let total = win.find.count.to_string();
        match current {
            Some(i) => i18n::tf("plugin.terminal.find.count", &[("index", &(i + 1).to_string()), ("count", &total)]),
            None => i18n::tf("plugin.terminal.find.total", &[("count", &total)]),
        }
    };
    let prev = part(win, Hit::Prev);
    let left = if win.lay.compact { fr.0 + fr.2 } else { part(win, Hit::Regex).0 + 36.0 } + 6.0;
    if !count.is_empty() {
        let room = prev.0 - 4.0 - left;
        let tw = me.text.width(&count, 12.0, Weight::Regular).min(room);
        me.text.draw_fit(cv, &count, prev.0 - 4.0 - tw, prev.1 + prev.3 / 2.0 + 4.0, 12.0, Weight::Regular, muted, room);
    }
    let win = &me.wins[wi];
    let fx = &win.fx;
    tool(cv, prev, icons::chevron_up, muted, fx.get(Hit::Prev));
    tool(cv, part(win, Hit::Next), icons::chevron_down, muted, fx.get(Hit::Next));
    tool(cv, part(win, Hit::FindClose), icons::close, muted, fx.get(Hit::FindClose));
}

fn paint_panes(me: &mut Main, wi: usize, cv: &mut Canvas, body: R) {
    if !cv.visible(body.0, body.1, body.2, body.3) {
        return;
    }
    let Main { wins, panes, text, cells, colors, scratch, .. } = me;
    let win = &wins[wi];
    let Some(tab) = win.tab() else {
        fill_rect(cv, body.0, body.1, body.2, body.3, colors.bg);
        return;
    };
    let split = win.lay.split;
    if split {
        // The gaps between the panes.
        fill_rect(cv, body.0, body.1, body.2, body.3, c("palette.panel"));
    }
    let overlay = win.dialog.is_some() || win.menu.is_some();
    for id in tab.layout.leaves() {
        let Some(p) = panes.iter().find(|p| p.id == id) else { continue };
        let r = p.rect;
        let outer = if split { (r.0 - FRAME, r.1 - FRAME, r.2 + 2.0 * FRAME, r.3 + 2.0 * FRAME) } else { r };
        if !cv.visible(outer.0, outer.1, outer.2, outer.3) {
            continue;
        }
        let focused = id == tab.focus;
        let sel = p.sel.filter(|s| s.valid(&p.term)).map(|s| s.range(&p.term));
        let link = win.link.filter(|l| l.0 == id).map(|l| (l.1, l.2));
        let ov = Overlay { selection: sel, matches: &p.matches, current: p.current, link, focused, active: win.focused && !overlay && !(win.find.open && win.find.field.focused) };
        if split {
            let fc = if focused { fade(colors.accent, 0.9) } else { fade(colors.fg, 0.12) };
            lite_ui::canvas::fill_ring(cv, (outer.0, outer.1, outer.2, outer.3, 3.0), (r.0, r.1, r.2, r.3, 1.0), fc);
        }
        render::paint(cv, text, &p.term, r, cells, colors, &ov, scratch);
        // Scrolled back: how far, at the top right.
        let off = p.term.display_offset();
        if off > 0 {
            let label = format!("↑ {off}");
            let tw = text.width(&label, 11.5, Weight::Medium);
            let (bx, by) = (r.0 + r.2 - tw - 18.0, r.1 + 6.0);
            if cv.visible(bx, by, tw + 12.0, 20.0) {
                lite_ui::canvas::fill_rrect(cv, bx, by, tw + 12.0, 20.0, 10.0, fade(colors.fg, 0.16));
                text.draw(cv, &label, bx + 6.0, by + 14.0, 11.5, Weight::Medium, colors.fg);
            }
        }
    }
}

fn paint_status(me: &mut Main, wi: usize, cv: &mut Canvas) {
    let win = &me.wins[wi];
    let s = win.lay.status;
    fill_rect(cv, s.0, s.1, s.2, s.3, c("palette.panel"));
    fill_rect(cv, s.0, s.1, s.2, 1.0, c("control.separator"));
    let Some(p) = win.focus().and_then(|id| me.panes.iter().find(|p| p.id == id)) else { return };
    let mut left = p.shell.clone();
    if let Some(cwd) = p.cwd() {
        let home = std::env::var("HOME").unwrap_or_default();
        let d = cwd.to_string_lossy().into_owned();
        let d = match d.strip_prefix(&home) {
            Some(rest) if !home.is_empty() && (rest.is_empty() || rest.starts_with('/')) => format!("~{rest}"),
            _ => d,
        };
        left.push_str("  ·  ");
        left.push_str(&d);
    }
    let size = format!("{}×{}", p.term.cols(), p.term.rows());
    let muted = c("palette.muted");
    let base = s.1 + s.3 / 2.0 + 4.0;
    let sw = me.text.width(&size, 11.5, Weight::Regular);
    me.text.draw(cv, &size, s.0 + s.2 - 12.0 - sw, base, 11.5, Weight::Regular, muted);
    me.text.draw_fit(cv, &left, s.0 + 12.0, base, 11.5, Weight::Regular, muted, s.2 - sw - 36.0);
}
