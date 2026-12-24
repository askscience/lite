//! Processes: the list (column heads that sort, rows, the tree) and beside it the process
//! that is chosen: its graph, its figures, End process, and under More Force quit. Side by
//! side while the window is wide, one at a time when narrow (`PaneStack`, the process
//! slides in and the window's top has Back). LiteAura: `renderProcesses` and
//! `renderDetail` in `web/plugin.js`.

use lite_monitor_core::procs::{clock_ticks, ProcInfo};
use lite_ui::app::Cx;
use lite_ui::button::{Button, ButtonKind, IconButton, PILL_H, ROUND};
use lite_ui::canvas::clipped;
use lite_ui::chart::{self, Tone};
use lite_ui::keys::{self, Key};
use lite_ui::parts::{self, ColumnHead, ROW_PAD};
use lite_ui::text::{baseline, TITLE_SPACING};
use lite_ui::{data, i18n, inside, theme, top, Canvas, Text, Weight, R};

use crate::model::{self, Col};
use crate::overview::{self, COL_GAP, COL_W, COL_W_NARROW};
use crate::{paint_panes, Hit, Monitor, Pane};

/// The column heads: under the window's top.
const HEAD_Y: f32 = 66.0;
const HEAD_H: f32 = 36.1;
const LETTER: f32 = 36.0;
/// A step of the tree.
const INDENT: f32 = 18.0;
// The chosen process, from the top of its column.
const BADGE: f32 = 64.0;
const TITLE: f32 = 28.0;
const TITLE_LINE: f32 = 30.24;
const LINE: f32 = 20.3;
/// Its graph: the tile, and the drawing in it.
const TILE_H: f32 = 130.3;
const GRAPH_H: f32 = 64.0;
/// A row of its names and values.
const PAIR: f32 = 29.3;
const CMD: f32 = 12.0;
const CMD_LINE: f32 = 17.4;
const NOTE: f32 = 12.5;
const NOTE_LINE: f32 = 18.1;
/// Between its parts.
const SPACE: f32 = 18.0;

type Pairs = Vec<(String, String)>;

/// The laid-out Processes view.
#[derive(Default)]
pub struct Lay {
    pub list: R,
    pub detail: R,
    pub row_h: f32,
    /// The numbers of the list, from its left: which, x, width.
    pub cols: Vec<(Col, f32, f32)>,
    // The chosen process, y from the top of its column.
    pub has_proc: bool,
    pad: f32,
    name: String,
    ran: String,
    cpu: String,
    tile_y: f32,
    pairs: Pairs,
    pairs_y: f32,
    pub end_r: R,
    pub more_r: R,
    protected: Option<&'static str>,
    prot_lines: Vec<(usize, usize)>,
    prot_y: f32,
    rest: Pairs,
    rest_y: f32,
    note: String,
    note_lines: Vec<(usize, usize)>,
    note_y: f32,
    cmd: String,
    cmd_lines: Vec<(usize, usize)>,
    cmd_y: f32,
    h: f32,
}

fn shown(list: &Pairs) -> Vec<(&str, &str)> {
    list.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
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
        // The panel beside the list is about something from the start: the first row, once
        // there are figures to sort by.
        if self.selected.is_none() && self.search.is_empty() {
            let first = self.rows.first().map(|r| &snap.processes[r.0]);
            self.selected = first.filter(|p| p.cpu > 0.0 || self.sort.col != model::Col::Cpu).map(|p| (p.pid, p.start));
        }
    }

    /// Where the rows are: the column heads and the window's top stay over them.
    fn list_body(&self) -> R {
        let l = self.lay.list;
        let y = HEAD_Y + theme::line(HEAD_H);
        (l.0, l.1 + y, l.2, (l.3 - y).max(0.0))
    }

    /// Where the chosen process shows: its column under the window's top.
    fn detail_body(&self) -> R {
        let d = self.lay.detail;
        (d.0, d.1 + top::H, d.2, (d.3 - top::H).max(0.0))
    }

    /// Whether pane `p` takes input (stacked, only the top one).
    fn live(&self, p: Pane) -> bool {
        !self.panes.is_stacked() || self.panes.top() == p
    }

    pub fn layout_list(&mut self) {
        let body = self.body();
        self.lay.row_h = theme::line(parts::ROW_TWO);
        let beside = parts::details_w(self.w).filter(|_| !self.panes.is_stacked());
        match beside {
            None => {
                self.lay.list = body;
                self.lay.detail = body;
            }
            Some(dw) => {
                self.lay.list = (body.0, body.1, body.2 - dw, body.3);
                self.lay.detail = (body.0 + body.2 - dw, body.1, dw, body.3);
            }
        }
        // The numbers, from the right; the name has the rest.
        let narrow = beside.is_none();
        let pad = parts::page_pad(self.w);
        let (cw, cols): (f32, &[Col]) = if narrow { (COL_W_NARROW, &[Col::Mem, Col::Cpu]) } else { (COL_W, &[Col::Mem, Col::Cpu, Col::Pid]) };
        let mut right = self.lay.list.2 - pad;
        self.lay.cols.clear();
        for &c in cols {
            self.lay.cols.push((c, right - cw, cw));
            right -= cw + COL_GAP;
        }
        self.lay.cols.push((Col::Name, pad, (right - pad).max(40.0)));
        self.lay.cols.reverse();
        self.list_scroll.layout(self.rows.len() as f32 * self.lay.row_h + 24.0, self.list_body().3);
        self.layout_detail();
    }

    fn layout_detail(&mut self) {
        let d = self.lay.detail;
        self.lay.pad = if self.panes.is_stacked() { parts::page_pad(d.2) } else { parts::DETAILS_PAD };
        let inner = (d.2 - 2.0 * self.lay.pad).max(40.0);
        let Some(p) = self.current().cloned() else {
            self.lay.has_proc = false;
            self.detail_scroll.layout(0.0, self.detail_body().3);
            return;
        };
        let (l, t) = (self.loc, i18n::t);
        let lay = &mut self.lay;
        lay.has_proc = true;
        let snap = self.snap.as_ref();
        let uptime = snap.map_or(0.0, |s| s.cpu.uptime);
        lay.ran = i18n::tf("lite.monitor.running", &[("time", &model::age(p.start, clock_ticks() as f64, uptime))]);
        lay.cpu = format!("{} {}", t("plugin.monitor.col.cpu"), model::percent(p.cpu, l));
        let mut y = parts::DETAILS_TOP + BADGE + 14.0 + theme::line(TITLE_LINE) + 7.0 + theme::line(LINE) + SPACE;
        lay.tile_y = y;
        y += TILE_H + SPACE;
        // As the row says it, with its number.
        let parent = snap.and_then(|s| s.processes.iter().find(|q| q.pid == p.ppid)).map_or_else(|| p.ppid.to_string(), |q| format!("{} · {}", q.name, q.pid));
        lay.pairs = vec![
            (t("plugin.monitor.col.pid").into(), p.pid.to_string()),
            (t("plugin.monitor.col.user").into(), p.user.clone()),
            (t("plugin.monitor.card.memory").into(), model::bytes(p.mem as f64, l)),
            (t("plugin.monitor.threads").into(), model::number(p.threads as f64, 0, l)),
            (t("plugin.monitor.parent").into(), parent),
        ];
        lay.pairs_y = y;
        y += lay.pairs.len() as f32 * theme::line(PAIR) - 9.0 + 20.0;
        let ew = Button::new(t("plugin.monitor.end"), ButtonKind::Danger).width(&self.text).min(inner - ROUND - 8.0);
        lay.end_r = (lay.pad, y + (ROUND - PILL_H) / 2.0, ew, PILL_H);
        lay.more_r = (lay.pad + ew + 8.0, y, ROUND, ROUND);
        y += ROUND + SPACE;
        let note_line = theme::line(NOTE_LINE);
        lay.protected = p.protected;
        lay.prot_lines.clear();
        if let Some(code) = p.protected {
            self.text.wrap(model::protected_text(code), NOTE, Weight::Regular, inner, &mut lay.prot_lines);
            lay.prot_y = y;
            y += lay.prot_lines.len() as f32 * note_line + SPACE;
        }
        // The rest: what the first list leaves out.
        lay.rest = vec![(t("plugin.monitor.state").into(), model::state_label(&p.state)), (t("plugin.monitor.widget.ram").into(), model::percent(p.mem_pct, l))];
        if let Some(v) = p.gpu_mem.filter(|v| *v > 0) {
            lay.rest.push((t("plugin.monitor.vram").into(), model::bytes(v as f64, l)));
        }
        if let Some(b) = p.gpu_busy {
            lay.rest.push((t("plugin.monitor.gpuShort").into(), model::percent(b, l)));
        }
        if let Some(ai) = p.ai {
            lay.rest.push((t("plugin.monitor.aiKind").into(), ai.to_string()));
        }
        lay.rest_y = y;
        y += lay.rest.len() as f32 * theme::line(PAIR) - 9.0 + SPACE;
        lay.note.clear();
        lay.note_lines.clear();
        if p.cpu > 100.0 {
            let n = model::number(snap.map_or(1, |s| s.cpu.cores.len()) as f64, 0, l);
            lay.note = i18n::tf("plugin.monitor.cpuNote", &[("n", &n)]);
            self.text.wrap(&lay.note, NOTE, Weight::Regular, inner, &mut lay.note_lines);
            lay.note_y = y;
            y += lay.note_lines.len() as f32 * note_line + SPACE;
        }
        lay.cmd.clone_from(&p.cmd);
        lay.cmd_lines.clear();
        if !p.cmd.is_empty() {
            wrap_anywhere(&self.text, &p.cmd, CMD, Weight::Mono, inner, &mut lay.cmd_lines);
            lay.cmd_y = y;
            y += lay.cmd_lines.len() as f32 * theme::line(CMD_LINE) + SPACE;
        }
        lay.name = p.name;
        lay.h = y;
        self.detail_scroll.layout(y - top::H, self.detail_body().3);
        self.trail.assign(self.trails.of(p.pid, p.start));
    }

    /// Scrolls the selected row into view.
    pub fn reveal_selected(&mut self) {
        let Some((pid, start)) = self.selected else { return };
        let Some(snap) = &self.snap else { return };
        if let Some(i) = self.rows.iter().position(|r| snap.processes[r.0].pid == pid && snap.processes[r.0].start == start) {
            let y = i as f32 * self.lay.row_h;
            self.list_scroll.reveal(y, y + self.lay.row_h);
        }
    }

    fn row_rect(&self, i: usize) -> R {
        let b = self.list_body();
        let x = parts::page_pad(self.w) - ROW_PAD;
        (b.0 + x, b.1 + i as f32 * self.lay.row_h - self.list_scroll.offset(), b.2 - 2.0 * x, self.lay.row_h)
    }

    /// A rectangle of the chosen process's column on the window.
    fn detail_to_window(&self, r: R) -> R {
        let d = self.lay.detail;
        (d.0 + r.0, d.1 + r.1 - self.detail_scroll.offset(), r.2, r.3)
    }

    /// The head of column `i`: the whole height of the row, to be easy to hit.
    fn head_rect(&self, i: usize) -> Option<R> {
        let (_, x, w) = *self.lay.cols.get(i)?;
        Some((self.lay.list.0 + x, self.lay.list.1 + HEAD_Y, w, theme::line(HEAD_H)))
    }

    pub fn list_hit(&self, x: f32, y: f32) -> Option<Hit> {
        if self.panes.running() {
            return None;
        }
        if self.live(Pane::List) && inside(self.lay.list, x, y) {
            if let Some(i) = (0..self.lay.cols.len()).find(|i| self.head_rect(*i).is_some_and(|r| inside(r, x, y))) {
                return Some(Hit::Col(i as u8));
            }
            let b = self.list_body();
            if !inside(b, x, y) {
                return None;
            }
            let i = ((y - b.1 + self.list_scroll.offset()) / self.lay.row_h).floor();
            return (i >= 0.0 && (i as usize) < self.rows.len() && inside(self.row_rect(i as usize), x, y)).then_some(Hit::Row(i as u32));
        }
        if self.live(Pane::Detail) && self.lay.has_proc && inside(self.detail_body(), x, y) {
            return [(self.lay.end_r, Hit::End), (self.lay.more_r, Hit::ProcMore)].into_iter().find(|(r, _)| inside(self.detail_to_window(*r), x, y)).map(|(_, h)| h);
        }
        None
    }

    pub fn list_rect_of(&self, h: Hit) -> Option<R> {
        match h {
            Hit::Col(i) => self.head_rect(i as usize),
            Hit::Row(i) => Some(self.row_rect(i as usize)),
            Hit::End => Some(self.detail_to_window(self.lay.end_r)),
            Hit::ProcMore => Some(self.detail_to_window(self.lay.more_r)),
            _ => None,
        }
    }

    pub fn scroll_list(&mut self, cx: &mut Cx<Self>, x: f32, y: f32, dy: f32) {
        if self.panes.running() {
            return;
        }
        if self.live(Pane::List) && inside(self.list_body(), x, y) {
            if self.list_scroll.by(dy) {
                cx.mark_scroll(self.id, self.list_body(), &self.list_scroll);
            }
        } else if self.live(Pane::Detail) && inside(self.detail_body(), x, y) && self.detail_scroll.by(dy) {
            cx.mark_scroll(self.id, self.detail_body(), &self.detail_scroll);
        }
    }

    pub fn tick_list(&mut self, cx: &mut Cx<Self>) {
        if self.live(Pane::List) {
            cx.mark_scroll(self.id, self.list_body(), &self.list_scroll);
        }
        if self.live(Pane::Detail) {
            cx.mark_scroll(self.id, self.detail_body(), &self.detail_scroll);
        }
    }

    /// Up and Down move the selection through the list.
    pub fn key_list(&mut self, cx: &mut Cx<Self>, k: Key) {
        let step: i64 = match k.code {
            keys::code::UP => -1,
            keys::code::DOWN => 1,
            keys::code::PAGE_UP => {
                if self.list_scroll.by(-self.list_body().3 * 0.9) {
                    cx.mark_scroll(self.id, self.list_body(), &self.list_scroll);
                }
                return;
            }
            keys::code::PAGE_DOWN => {
                if self.list_scroll.by(self.list_body().3 * 0.9) {
                    cx.mark_scroll(self.id, self.list_body(), &self.list_scroll);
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
        paint_panes(self, cv, |m, cv, p| match p {
            Pane::List => m.paint_list(cv),
            Pane::Detail => m.paint_detail(cv),
        });
    }

    fn paint_list(&mut self, cv: &mut Canvas) {
        let l = self.lay.list;
        self.list_scroll.pane(cv, self.list_body());
        if !cv.visible(l.0, l.1, l.2, l.3) {
            return;
        }
        let heads: [ColumnHead; 4] = std::array::from_fn(|i| {
            let (col, x, w) = self.lay.cols.get(i).copied().unwrap_or((Col::Pid, 0.0, 0.0));
            ColumnHead { label: if w > 0.0 { col.label() } else { "" }, x: l.0 + x, w, end: col != Col::Name, sorted: self.sort.col == col, hover: self.fx.get(Hit::Col(i as u8)) }
        });
        parts::column_heads(cv, &mut self.text, l.1 + HEAD_Y, theme::line(HEAD_H), &heads[..self.lay.cols.len().min(4)]);
        let body = self.list_body();
        let Some(snap) = self.snap.clone() else { return };
        if self.rows.is_empty() {
            self.empty.paint_in(cv, &mut self.text, body, "ui/search", i18n::t("plugin.monitor.noMatch"), "");
            return;
        }
        let off = self.list_scroll.offset();
        let row_h = self.lay.row_h;
        let first = (off / row_h).floor().max(0.0) as usize;
        let last = (((off + body.3) / row_h).ceil() as usize + 1).min(self.rows.len());
        let loc = self.loc;
        let rects: Vec<R> = (first..last).map(|i| self.row_rect(i)).collect();
        let (rows, text, fx, sel, cols) = (&self.rows, &mut self.text, &self.fx, self.selected, &self.lay.cols);
        clipped(cv, body, |cv| {
            for (i, r) in (first..last).zip(rects) {
                if !cv.visible(r.0, r.1, r.2, r.3) {
                    continue;
                }
                let (pi, depth) = rows[i];
                let p = &snap.processes[pi];
                let on = sel == Some((p.pid, p.start));
                data::row_ground(cv, r, on, fx.get(Hit::Row(i as u32)));
                for &(col, x, w) in cols {
                    let right = body.0 + x + w;
                    match col {
                        Col::Name | Col::User => {
                            let x = body.0 + x + depth.min(8) as f32 * INDENT;
                            parts::letter(cv, text, (x, r.1 + (r.3 - LETTER) / 2.0, LETTER, LETTER), &model::letter(&p.name));
                            let x = x + LETTER + COL_GAP;
                            overview::named(cv, text, r, x, right - x, &p.name, &p.user, p.ai, on);
                        }
                        Col::Cpu if p.cpu >= 80.0 => {
                            let ink = chart::tone_color(Tone::Hot, theme::current().color("palette.text"));
                            text.draw_right(cv, &model::percent(p.cpu, loc), right, baseline(r.1, r.3, 14.0), 14.0, Weight::Medium, ink);
                        }
                        Col::Cpu => _ = parts::row_figure(cv, text, r, right, &model::percent(p.cpu, loc)),
                        Col::Mem => _ = parts::row_note(cv, text, r, right, &model::bytes(p.mem as f64, loc)),
                        Col::Pid => _ = parts::row_note(cv, text, r, right, &p.pid.to_string()),
                    }
                }
            }
        });
        self.list_scroll.paint_bar(cv, body);
    }

    fn paint_detail(&mut self, cv: &mut Canvas) {
        let d = self.lay.detail;
        self.detail_scroll.pane(cv, self.detail_body());
        if !cv.visible(d.0, d.1, d.2, d.3) {
            return;
        }
        if !self.panes.is_stacked() {
            parts::side_ground(cv, d);
        }
        let body = self.detail_body();
        if !self.lay.has_proc {
            let key = if self.selected.is_some() { "plugin.monitor.detail.gone" } else { "plugin.monitor.detail.pick" };
            self.empty.paint_in(cv, &mut self.text, body, "ui/list", i18n::t(key), "");
            return;
        }
        let th = theme::current();
        let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
        let off = self.detail_scroll.offset();
        let (lay, text, fx, trail) = (&self.lay, &mut self.text, &self.fx, &self.trail);
        let w = d.2 - 2.0 * lay.pad;
        clipped(cv, body, |cv| {
            let (x, top) = (d.0 + lay.pad, d.1 - off);
            let mut y = top + parts::DETAILS_TOP;
            parts::letter(cv, text, (x, y, BADGE, BADGE), &model::letter(&lay.name));
            y += BADGE + 14.0;
            let line = theme::line(TITLE_LINE);
            let name = text.fit(&lay.name, TITLE, Weight::Bold, w);
            text.draw_spaced(cv, &name, x, baseline(y, line, TITLE), TITLE, Weight::Bold, TITLE_SPACING, fg);
            y += line + 7.0;
            text.draw_fit(cv, &lay.ran, x, baseline(y, theme::line(LINE), 14.0), 14.0, Weight::Regular, muted, w);
            let tile = (x, top + lay.tile_y, w, TILE_H);
            parts::tile(cv, tile);
            text.draw_fit(cv, &lay.cpu, x + parts::TILE_X, baseline(tile.1 + parts::TILE_Y, LINE, 14.0), 14.0, Weight::Bold, fg, w - 2.0 * parts::TILE_X);
            let graph = (x + parts::TILE_X, tile.1 + tile.3 - parts::TILE_Y - GRAPH_H, w - 2.0 * parts::TILE_X, GRAPH_H);
            // A quiet process stays low; one that works fills the graph.
            chart::sparkline(cv, graph, trail, chart::scale_max(trail.iter(), false, 25.0), model::TRAIL, None);
            parts::pairs(cv, text, x, top + lay.pairs_y, w, PAIR, &shown(&lay.pairs));
            let off = lay.protected.is_some();
            let at = |r: R| (d.0 + r.0, top + r.1, r.2, r.3);
            Button::new(i18n::t("plugin.monitor.end"), ButtonKind::Danger).disabled(off).paint(cv, text, at(lay.end_r), fx.get(Hit::End));
            let more = at(lay.more_r);
            lite_ui::access::add(cv, more, || lite_ui::access::Info::button(i18n::t("lite.monitor.more")).disabled(off));
            {
                let _q = lite_ui::access::quiet(cv);
                IconButton::new("ui/more").soft().disabled(off).paint(cv, more, fx.get(Hit::ProcMore));
            }
            let lines = |cv: &mut Canvas, text: &mut Text, s: &str, lines: &[(usize, usize)], y: f32, size: f32, step: f32, w: Weight| {
                let step = theme::line(step);
                for (i, &(a, b)) in lines.iter().enumerate() {
                    if let Some(s) = s.get(a..b) {
                        text.draw(cv, s, x, baseline(top + y + i as f32 * step, step, size), size, w, muted);
                    }
                }
            };
            if let Some(code) = lay.protected {
                lines(cv, text, model::protected_text(code), &lay.prot_lines, lay.prot_y, NOTE, NOTE_LINE, Weight::Regular);
            }
            parts::pairs(cv, text, x, top + lay.rest_y, w, PAIR, &shown(&lay.rest));
            lines(cv, text, &lay.note, &lay.note_lines, lay.note_y, NOTE, NOTE_LINE, Weight::Regular);
            lines(cv, text, &lay.cmd, &lay.cmd_lines, lay.cmd_y, CMD, CMD_LINE, Weight::Mono);
        });
        self.detail_scroll.paint_bar(cv, body);
    }
}
