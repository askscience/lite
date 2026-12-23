//! Processes: the list pane (column headers that sort, rows, the tree) and the
//! detail pane (command line, figures, End process and Force quit). Side by
//! side while the window is wide, one at a time when narrow (`PaneStack`, the
//! detail slides in with a Back button). LiteAura: `renderProcesses` and
//! `renderDetail` in `web/plugin.js`.

use lite_monitor_core::procs::ProcInfo;
use lite_ui::app::Cx;
use lite_ui::button::{Button, ButtonKind};
use lite_ui::canvas::{clipped, fill_rect};
use lite_ui::chart::{self, Tone};
use lite_ui::data;
use lite_ui::feedback::{self, Tone as BadgeTone};
use lite_ui::keys::{self, Key};
use lite_ui::{i18n, inside, panes, theme, Canvas, Text, Weight, R};

use crate::model::{self, Col};
use crate::{icons, paint_panes, Hit, Monitor, Pane};

/// Width of the detail pane beside the list (LiteAura: 260 to 340 px).
const DETAIL_W: f32 = 340.0;
const HEAD_H: f32 = 30.0;
const ROW_H: f32 = 34.0;
const ROW_H_COMPACT: f32 = 48.0;
const DBAR: f32 = 52.0;
const PAD: f32 = 12.0;
const GAP: f32 = 8.0;
const INDENT: f32 = 14.0;
const D_PAD_X: f32 = 14.0;
const CMD: f32 = 11.5;
const CMD_LINE: f32 = 16.5;
const NOTE: f32 = 11.5;
const NOTE_LINE: f32 = 15.5;
const BUTTON_H: f32 = 36.0;

/// The laid-out Processes view.
#[derive(Default)]
pub struct Lay {
    pub list: R,
    pub detail: R,
    pub compact: bool,
    pub row_h: f32,
    /// Columns: which, x from the list's left, width.
    pub cols: Vec<(Col, f32, f32)>,
    // Detail, y from the top of its scrolled body.
    pub title: String,
    pub has_proc: bool,
    cmd: String,
    cmd_lines: Vec<(usize, usize)>,
    kv_y: f32,
    note: String,
    note_lines: Vec<(usize, usize)>,
    note_y: f32,
    pub end_r: R,
    pub force_r: R,
    protected: Option<&'static str>,
    prot_lines: Vec<(usize, usize)>,
    prot_y: f32,
    body_h: f32,
}

/// Word wrap that also breaks a word longer than the line (a command line's
/// paths and flags), like CSS `overflow-wrap: anywhere`.
fn wrap_anywhere(text: &Text, s: &str, size: f32, w: Weight, max: f32, out: &mut Vec<(usize, usize)>) {
    text.wrap(s, size, w, max, out);
    if out.iter().all(|&(a, b)| text.width(&s[a..b], size, w) <= max) {
        return;
    }
    let lines = std::mem::take(out);
    for (a, b) in lines {
        let mut start = a;
        let mut x = 0.0;
        for (i, c) in lite_ui::emoji::pieces(&s[a..b]) {
            let adv = text.piece(c, size, w);
            if x + adv > max && a + i > start {
                out.push((start, a + i));
                start = a + i;
                x = 0.0;
            }
            x += adv;
        }
        out.push((start, b));
    }
}

impl Monitor {
    /// The selected process in the last reading.
    pub fn current(&self) -> Option<&ProcInfo> {
        let (pid, start) = self.selected?;
        self.snap.as_ref()?.processes.iter().find(|p| p.pid == pid && p.start == start)
    }

    pub fn rebuild_rows(&mut self) {
        let Some(snap) = self.snap.clone() else {
            self.rows.clear();
            return;
        };
        if self.tree {
            model::tree_rows(&snap.processes, self.sort, self.search.text(), &mut self.rows);
        } else {
            model::flat_rows(&snap.processes, self.sort, self.search.text(), &mut self.rows);
        }
    }

    fn list_body(&self) -> R {
        let l = self.lay.list;
        (l.0, l.1 + HEAD_H, l.2, (l.3 - HEAD_H).max(0.0))
    }

    fn detail_body(&self) -> R {
        let d = self.lay.detail;
        (d.0, d.1 + DBAR, d.2, (d.3 - DBAR).max(0.0))
    }

    /// Whether pane `p` takes input (stacked, only the top one).
    fn live(&self, p: Pane) -> bool {
        !self.panes.is_stacked() || self.panes.top() == p
    }

    pub fn layout_list(&mut self) {
        let body = self.body();
        let compact = self.compact();
        let stacked = self.panes.is_stacked();
        self.lay.compact = compact;
        self.lay.row_h = if compact { ROW_H_COMPACT } else { ROW_H };
        if stacked {
            self.lay.list = body;
            self.lay.detail = body;
        } else {
            let dw = DETAIL_W.min(body.2 * 0.5).max(260.0_f32.min(body.2 * 0.5));
            self.lay.list = (body.0, body.1, body.2 - dw, body.3);
            self.lay.detail = (body.0 + body.2 - dw, body.1, dw, body.3);
        }
        // Columns.
        let lw = self.lay.list.2;
        self.lay.cols.clear();
        let fixed: &[(Col, f32)] = if compact { &[(Col::Cpu, 58.0), (Col::Mem, 76.0)] } else { &[(Col::User, 110.0), (Col::Cpu, 64.0), (Col::Mem, 84.0), (Col::Pid, 64.0)] };
        let mut fixed_w: f32 = fixed.iter().map(|c| c.1).sum::<f32>() + GAP * fixed.len() as f32;
        let mut user_w = 110.0;
        if !compact {
            // The user column gives up to 50 px before the name gets narrower than 80.
            let name_w = lw - 2.0 * PAD - fixed_w;
            if name_w < 80.0 {
                user_w = (110.0 - (80.0 - name_w)).max(60.0);
                fixed_w -= 110.0 - user_w;
            }
        }
        let name_w = (lw - 2.0 * PAD - fixed_w).max(40.0);
        let mut x = PAD;
        self.lay.cols.push((Col::Name, x, name_w));
        x += name_w + GAP;
        for &(c, w) in fixed {
            let w = if c == Col::User { user_w } else { w };
            self.lay.cols.push((c, x, w));
            x += w + GAP;
        }
        let content = self.rows.len() as f32 * self.lay.row_h + 2.0 + 12.0;
        self.list_scroll.layout(content, self.list_body().3);
        self.layout_detail();
    }

    fn layout_detail(&mut self) {
        let d = self.lay.detail;
        let inner = d.2 - 2.0 * D_PAD_X;
        let back = if self.panes.is_stacked() { 44.0 } else { 0.0 };
        let Some(p) = self.current().cloned() else {
            self.lay.has_proc = false;
            self.lay.title = self.text.fit(i18n::t("plugin.monitor.detail.title"), 15.0, Weight::Medium, d.2 - 2.0 * D_PAD_X - back);
            self.lay.body_h = self.empty.layout(&self.text, "", inner) + 40.0;
            self.detail_scroll.layout(self.lay.body_h, self.detail_body().3);
            return;
        };
        let l = self.loc;
        self.lay.has_proc = true;
        self.lay.title = self.text.fit(&p.name, 15.0, Weight::Medium, d.2 - 2.0 * D_PAD_X - back);
        let mut y = 12.0;
        self.lay.cmd.clone_from(&p.cmd);
        if p.cmd.is_empty() {
            self.lay.cmd_lines.clear();
        } else {
            wrap_anywhere(&self.text, &p.cmd, CMD, Weight::Mono, inner, &mut self.lay.cmd_lines);
            y += self.lay.cmd_lines.len() as f32 * lite_ui::theme::line(CMD_LINE) + 12.0;
        }
        let mem = format!("{} ({})", model::bytes(p.mem as f64, l), model::percent(p.mem_pct, l));
        let mut rows: Vec<(&str, String)> = vec![
            (i18n::t("plugin.monitor.col.pid"), p.pid.to_string()),
            (i18n::t("plugin.monitor.parent"), p.ppid.to_string()),
            (i18n::t("plugin.monitor.col.user"), p.user.clone()),
            (i18n::t("plugin.monitor.state"), model::state_label(&p.state)),
            (i18n::t("plugin.monitor.col.cpu"), model::percent(p.cpu, l)),
            (i18n::t("plugin.monitor.card.memory"), mem),
            (i18n::t("plugin.monitor.threads"), model::number(p.threads as f64, 0, l)),
        ];
        // GPU rows only when the core has GPU figures for it.
        if let Some(v) = p.gpu_mem.filter(|v| *v > 0) {
            rows.push((i18n::t("plugin.monitor.vram"), model::bytes(v as f64, l)));
        }
        if let Some(b) = p.gpu_busy {
            rows.push((i18n::t("plugin.monitor.gpuShort"), model::percent(b, l)));
        }
        if let Some(ai) = p.ai {
            rows.push((i18n::t("plugin.monitor.aiKind"), ai.to_string()));
        }
        self.lay.kv_y = y;
        y += self.kv.layout(&self.text, rows.iter().map(|(k, v)| (*k, v.as_str())), inner, 0.0) + 12.0;
        self.lay.note.clear();
        self.lay.note_lines.clear();
        if p.cpu > 100.0 {
            let n = model::number(self.snap.as_ref().map(|s| s.cpu.cores.len()).unwrap_or(1) as f64, 0, l);
            self.lay.note = i18n::tf("plugin.monitor.cpuNote", &[("n", &n)]);
            self.text.wrap(&self.lay.note, NOTE, Weight::Regular, inner, &mut self.lay.note_lines);
            self.lay.note_y = y;
            y += self.lay.note_lines.len() as f32 * lite_ui::theme::line(NOTE_LINE) + 12.0;
        }
        let end = Button::new(i18n::t("plugin.monitor.end"), ButtonKind::Ghost).icon(icons::stop);
        let force = Button::new(i18n::t("plugin.monitor.force"), ButtonKind::Danger).icon(icons::close);
        let (ew, fw) = (end.width(&self.text).min(inner), force.width(&self.text).min(inner));
        let x = D_PAD_X;
        self.lay.end_r = (x, y, ew, BUTTON_H);
        if ew + 8.0 + fw <= inner {
            self.lay.force_r = (x + ew + 8.0, y, fw, BUTTON_H);
            y += BUTTON_H + 12.0;
        } else {
            self.lay.force_r = (x, y + BUTTON_H + 8.0, fw, BUTTON_H);
            y += 2.0 * BUTTON_H + 8.0 + 12.0;
        }
        self.lay.protected = p.protected;
        self.lay.prot_lines.clear();
        if let Some(code) = p.protected {
            self.text.wrap(model::protected_text(code), NOTE, Weight::Regular, inner, &mut self.lay.prot_lines);
            self.lay.prot_y = y;
            y += self.lay.prot_lines.len() as f32 * lite_ui::theme::line(NOTE_LINE) + 12.0;
        }
        self.lay.body_h = y + 6.0;
        self.detail_scroll.layout(self.lay.body_h, self.detail_body().3);
    }

    /// Scrolls the selected row into view.
    pub fn reveal_selected(&mut self) {
        let Some((pid, start)) = self.selected else { return };
        let Some(snap) = &self.snap else { return };
        if let Some(i) = self.rows.iter().position(|r| snap.processes[r.0].pid == pid && snap.processes[r.0].start == start) {
            let top = 2.0 + i as f32 * self.lay.row_h;
            self.list_scroll.reveal(top, top + self.lay.row_h);
        }
    }

    fn row_rect(&self, i: usize) -> R {
        let b = self.list_body();
        (b.0, b.1 + 2.0 + i as f32 * self.lay.row_h - self.list_scroll.offset(), b.2, self.lay.row_h)
    }

    /// A detail body rectangle (content coordinates) on the window.
    fn detail_to_window(&self, r: R) -> R {
        let b = self.detail_body();
        (b.0 + r.0, b.1 + r.1 - self.detail_scroll.offset(), r.2, r.3)
    }

    pub fn list_hit(&self, x: f32, y: f32) -> Option<Hit> {
        if self.panes.running() {
            return None;
        }
        if self.live(Pane::List) && inside(self.lay.list, x, y) {
            let l = self.lay.list;
            if y < l.1 + HEAD_H {
                return self.lay.cols.iter().position(|(_, cx, w)| x >= l.0 + cx && x < l.0 + cx + w + GAP).map(|i| Hit::Col(i as u8));
            }
            let b = self.list_body();
            if !inside(b, x, y) {
                return None;
            }
            let i = ((y - b.1 - 2.0 + self.list_scroll.offset()) / self.lay.row_h).floor();
            return (i >= 0.0 && (i as usize) < self.rows.len()).then_some(Hit::Row(i as u32));
        }
        if self.live(Pane::Detail) && inside(self.lay.detail, x, y) {
            let d = self.lay.detail;
            if self.panes.is_stacked() && y < d.1 + DBAR && inside((d.0 + 10.0, d.1 + DBAR / 2.0 - 16.0, 32.0, 32.0), x, y) {
                return Some(Hit::Back);
            }
            if !self.lay.has_proc || !inside(self.detail_body(), x, y) {
                return None;
            }
            if inside(self.detail_to_window(self.lay.end_r), x, y) {
                return Some(Hit::End);
            }
            if inside(self.detail_to_window(self.lay.force_r), x, y) {
                return Some(Hit::Force);
            }
        }
        None
    }

    pub fn list_rect_of(&self, h: Hit) -> Option<R> {
        match h {
            Hit::Col(i) => {
                let (_, x, w) = *self.lay.cols.get(i as usize)?;
                let l = self.lay.list;
                Some((l.0 + x, l.1, w + GAP, HEAD_H))
            }
            Hit::Row(i) => Some(self.row_rect(i as usize)),
            Hit::Back => {
                let d = self.lay.detail;
                Some((d.0 + 10.0, d.1 + DBAR / 2.0 - 16.0, 32.0, 32.0))
            }
            Hit::End => Some(self.detail_to_window(self.lay.end_r)),
            Hit::Force => Some(self.detail_to_window(self.lay.force_r)),
            _ => None,
        }
    }

    pub fn scroll_list(&mut self, cx: &mut Cx<Self>, x: f32, y: f32, dy: f32) {
        if self.panes.running() {
            return;
        }
        if self.live(Pane::List) && inside(self.list_body(), x, y) {
            if self.list_scroll.by(dy) {
                cx.mark_area(self.id, self.list_body());
            }
        } else if self.live(Pane::Detail) && inside(self.detail_body(), x, y) && self.detail_scroll.by(dy) {
            cx.mark_area(self.id, self.detail_body());
        }
    }

    pub fn tick_list(&mut self, cx: &mut Cx<Self>) {
        if self.list_scroll.running() {
            cx.mark_area(self.id, self.list_body());
        }
        if self.detail_scroll.running() {
            cx.mark_area(self.id, self.detail_body());
        }
    }

    /// Up and Down move the selection through the list.
    pub fn key_list(&mut self, cx: &mut Cx<Self>, k: Key) {
        let step: i64 = match k.code {
            keys::code::UP => -1,
            keys::code::DOWN => 1,
            keys::code::PAGE_UP => {
                if self.list_scroll.by(-self.list_body().3 * 0.9) {
                    cx.mark_area(self.id, self.list_body());
                }
                return;
            }
            keys::code::PAGE_DOWN => {
                if self.list_scroll.by(self.list_body().3 * 0.9) {
                    cx.mark_area(self.id, self.list_body());
                }
                return;
            }
            _ => return,
        };
        let Some(snap) = self.snap.clone() else { return };
        if self.rows.is_empty() || (self.panes.is_stacked() && self.panes.top() != Pane::List) {
            return;
        }
        let at = self.selected.and_then(|(pid, start)| self.rows.iter().position(|r| snap.processes[r.0].pid == pid && snap.processes[r.0].start == start));
        let next = match at {
            Some(i) => (i as i64 + step).clamp(0, self.rows.len() as i64 - 1) as usize,
            None => 0,
        };
        let p = &snap.processes[self.rows[next].0];
        self.selected = Some((p.pid, p.start));
        self.detail_scroll.reset();
        self.layout_detail();
        self.reveal_selected();
        cx.mark_area(self.id, self.body());
    }

    // ---------- Painting ----------

    pub fn paint_processes(&mut self, cv: &mut Canvas) {
        let stacked = self.panes.is_stacked();
        paint_panes(self, cv, |m, cv, p| match p {
            Pane::List => m.paint_list(cv),
            Pane::Detail => m.paint_detail(cv),
        });
        if !stacked {
            let d = self.lay.detail;
            fill_rect(cv, d.0, d.1, 1.0, d.3, theme::current().color("control.separator"));
        }
    }

    fn paint_list(&mut self, cv: &mut Canvas) {
        let l = self.lay.list;
        if !cv.visible(l.0, l.1, l.2, l.3) {
            return;
        }
        let th = theme::current();
        let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
        let line = th.color("monitor.card_edge");
        // Column headers.
        fill_rect(cv, l.0, l.1 + HEAD_H - 1.0, l.2, 1.0, line);
        let hy = (l.1 + HEAD_H / 2.0 + 10.5 * 0.36).round();
        for (i, &(col, x, w)) in self.lay.cols.iter().enumerate() {
            let sorted = self.sort.col == col;
            let c = if sorted || self.fx.get(Hit::Col(i as u8)) > 0.5 { fg } else { muted };
            let label = col.label().to_uppercase();
            let right = col != Col::Name && col != Col::User;
            let lw = self.text.width(&label, 10.5, Weight::Mono);
            let arrow = if sorted { 15.0 } else { 0.0 };
            let lx = if right { l.0 + x + w - lw - arrow } else { l.0 + x };
            self.text.draw_fit(cv, &label, lx, hy, 10.5, Weight::Mono, c, w - arrow);
            if sorted {
                let ax = (lx + lw.min(w - arrow) + 9.0).round();
                if self.sort.dir < 0 {
                    lite_ui::icons::chevron_down(cv, ax, l.1 + HEAD_H / 2.0, 12.0, c);
                } else {
                    lite_ui::icons::chevron_up(cv, ax, l.1 + HEAD_H / 2.0, 12.0, c);
                }
            }
        }
        let body = self.list_body();
        let Some(snap) = self.snap.clone() else { return };
        if self.rows.is_empty() {
            let title = i18n::t("plugin.monitor.noMatch");
            let w = body.2;
            let h = self.empty.layout(&self.text, "", w);
            self.empty.paint(cv, &mut self.text, (body.0, body.1 + 40.0, w, h), icons::search, title, "");
            return;
        }
        let off = self.list_scroll.offset();
        let row_h = self.lay.row_h;
        let first = (((off - 2.0) / row_h).floor().max(0.0)) as usize;
        let last = (((off + body.3) / row_h).ceil() as usize + 1).min(self.rows.len());
        let selected_bg = data::selected_fill();
        let l_ = self.loc;
        let cols = self.lay.cols.clone();
        let compact = self.lay.compact;
        let (rows, text, fx, sel) = (&self.rows, &mut self.text, &self.fx, self.selected);
        clipped(cv, body, |cv| {
            for (i, &(pi, depth)) in rows.iter().enumerate().take(last).skip(first) {
                let r = (body.0, body.1 + 2.0 + i as f32 * row_h - off, body.2, row_h);
                if !cv.visible(r.0, r.1, r.2, r.3) {
                    continue;
                }
                let p = &snap.processes[pi];
                if sel == Some((p.pid, p.start)) {
                    fill_rect(cv, r.0, r.1, r.2, r.3, selected_bg);
                } else {
                    data::row_hover(cv, (r.0 + 4.0, r.1, r.2 - 8.0, r.3), fx.get(Hit::Row(i as u32)));
                }
                let cy = r.1 + r.3 / 2.0;
                for &(col, x, w) in &cols {
                    let x = r.0 + x;
                    match col {
                        Col::Name => {
                            let indent = depth.min(10) as f32 * INDENT;
                            let nc = if p.protected.is_some() { muted } else { fg };
                            let name_y = if compact { (r.1 + 21.0).round() } else { (cy + 12.5 * 0.36).round() };
                            let badge_w = p.ai.map(|a| feedback::badge_width(text, a) + 6.0).unwrap_or(0.0);
                            let room = (w - indent - badge_w).max(16.0);
                            let end = text.draw_fit(cv, &p.name, x + indent, name_y, 12.5, Weight::Regular, nc, room);
                            if let Some(a) = p.ai {
                                let bw = feedback::badge_width(text, a);
                                feedback::badge(cv, text, end + 6.0 + bw, name_y - 4.0, a, BadgeTone::Accent);
                            }
                            if compact {
                                let sub = format!("{} · {}", p.user, p.pid);
                                text.draw_fit(cv, &sub, x + indent, (r.1 + 37.0).round(), 10.5, Weight::Mono, muted, w - indent);
                            }
                        }
                        Col::User => {
                            text.draw_fit(cv, &p.user, x, (cy + 12.5 * 0.36).round(), 12.5, Weight::Regular, muted, w);
                        }
                        Col::Cpu | Col::Mem | Col::Pid => {
                            let (s, c) = match col {
                                Col::Cpu => (model::percent(p.cpu, l_), chart::tone_color(if p.cpu >= 80.0 { Tone::Hot } else { Tone::Normal }, fg)),
                                Col::Mem => (model::bytes(p.mem as f64, l_), fg),
                                _ => (p.pid.to_string(), muted),
                            };
                            text.draw_right(cv, &s, x + w, (cy + 11.5 * 0.36).round(), 11.5, Weight::Mono, c);
                        }
                    }
                }
            }
        });
        self.list_scroll.paint_bar(cv, body);
    }

    fn paint_detail(&mut self, cv: &mut Canvas) {
        let d = self.lay.detail;
        if !cv.visible(d.0, d.1, d.2, d.3) {
            return;
        }
        let th = theme::current();
        let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
        // Bar: Back (stacked) and the title.
        fill_rect(cv, d.0, d.1 + DBAR - 1.0, d.2, 1.0, th.color("monitor.card_edge"));
        let mut tx = d.0 + D_PAD_X;
        if self.panes.is_stacked() {
            panes::back_button(cv, d.0 + 26.0, d.1 + DBAR / 2.0, self.fx.get(Hit::Back));
            tx = d.0 + 48.0;
        }
        self.text.draw(cv, &self.lay.title, tx, (d.1 + DBAR / 2.0 + 15.0 * 0.36).round(), 15.0, Weight::Medium, fg);
        let body = self.detail_body();
        if !self.lay.has_proc {
            let key = if self.selected.is_some() { "plugin.monitor.detail.gone" } else { "plugin.monitor.detail.pick" };
            let h = self.empty.layout(&self.text, "", body.2);
            self.empty.paint(cv, &mut self.text, (body.0, body.1 + 30.0, body.2, h), icons::list, i18n::t(key), "");
            return;
        }
        let off = self.detail_scroll.offset();
        let (lay, text, kv, fx) = (&self.lay, &mut self.text, &self.kv, &self.fx);
        let x = body.0 + D_PAD_X;
        clipped(cv, body, |cv| {
            let top = body.1 - off;
            let mut y = top + 12.0 + CMD;
            for &(a, b) in &lay.cmd_lines {
                if let Some(s) = lay.cmd.get(a..b) {
                    text.draw(cv, s, x, y.round(), CMD, Weight::Mono, muted);
                }
                y += lite_ui::theme::line(CMD_LINE);
            }
            kv.paint(cv, text, x, top + lay.kv_y, body.2 - 2.0 * D_PAD_X, |_| 0.0, |_| fg);
            let mut y = top + lay.note_y + NOTE;
            for &(a, b) in &lay.note_lines {
                if let Some(s) = lay.note.get(a..b) {
                    text.draw(cv, s, x, y.round(), NOTE, Weight::Regular, muted);
                }
                y += lite_ui::theme::line(NOTE_LINE);
            }
            let disabled = lay.protected.is_some();
            let at = |r: R| (body.0 + r.0, top + r.1, r.2, r.3);
            Button::new(i18n::t("plugin.monitor.end"), ButtonKind::Ghost).icon(icons::stop).disabled(disabled).paint(cv, text, at(lay.end_r), fx.get(Hit::End));
            Button::new(i18n::t("plugin.monitor.force"), ButtonKind::Danger).icon(icons::close).disabled(disabled).paint(cv, text, at(lay.force_r), fx.get(Hit::Force));
            if let Some(code) = lay.protected {
                let msg = model::protected_text(code);
                let mut y = top + lay.prot_y + NOTE;
                for &(a, b) in &lay.prot_lines {
                    if let Some(s) = msg.get(a..b) {
                        text.draw(cv, s, x, y.round(), NOTE, Weight::Regular, muted);
                    }
                    y += lite_ui::theme::line(NOTE_LINE);
                }
            }
        });
        self.detail_scroll.paint_bar(cv, body);
    }
}
