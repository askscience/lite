//! The views under the bar: the month grid with the day's events, the week and
//! day time grid, the agenda; dragging events; the small dialogs (scope of a
//! change to a recurring event, the calendar an import goes to).
//!
//! Everything is laid out once per data or size change (texts measured, cut
//! and placed in `layout_*`) and painted from those layouts.

use chrono::{Datelike, Local, NaiveDate, Timelike};

use lite_calendar_core::store;
use lite_ui::app::Cx;
use lite_ui::button::{self, Button, ButtonKind};
use lite_ui::canvas::{fill_circle, fill_rect, fill_rrect, shadow};
use lite_ui::color::{fade, mix};
use lite_ui::data;
use lite_ui::editorial;
use lite_ui::feedback::Empty;
use lite_ui::field;
use lite_ui::menu::Select;
use lite_ui::overlay::Modal;
use lite_ui::tiny_skia::Color;
use lite_ui::{i18n, inside, theme, widgets, Canvas, Text, Weight, R};

use crate::model::{self, Bar, Item, Segment};
use crate::{icons, Cal, Drag, Hit, LHit, PickCal, ScopeAsk, View, DRAG_THRESHOLD, HEADER};

/// The large month title's band and the weekday row.
const HERO_H: f32 = 70.0;
const WEEKDAYS_H: f32 = 30.0;
const CELL_MIN: f32 = 84.0;
const CELL_MIN_NARROW: f32 = 52.0;
const NUM_H: f32 = 22.0;
const CHIP_LINE: f32 = 15.0;
const CHIP_GAP: f32 = 3.0;
const CHIPS_MAX: usize = 3;
/// Events collapse to their dots at this width and under.
const DOTS_MAX: f32 = 560.0;

const ROW_H: f32 = 52.0;
const PAD_X: f32 = 18.0;
const TOOL: f32 = 32.0;

pub const HOUR: f32 = 44.0;
const LANE_H: f32 = 20.0;
const STRIP_MAX: f32 = 92.0;

/// A day of the month grid.
#[derive(Default)]
pub struct Cell {
    pub date: NaiveDate,
    pub r: R,
    pub other: bool,
    pub num: String,
    /// Indexes into the items, at most three.
    pub chips: Vec<usize>,
    pub more: String,
}

#[derive(Default)]
pub struct MonthLay {
    pub hero_h: f32,
    title: String,
    meta: String,
    labels: Vec<String>,
    pub cells: Vec<Cell>,
    dots: bool,
    pad: f32,
    /// Where the day's events start (wide) and the whole height, in the content.
    detail_top: f32,
    content_h: f32,
}

/// A row of the day's events or of the agenda.
pub struct Row {
    pub item: usize,
    /// Top in the list's content.
    pub y: f32,
    time: String,
    sub: String,
    tools: bool,
}

/// An agenda day heading.
struct Head {
    y: f32,
    label: String,
    meta: String,
}

/// The day's events (month view) or the agenda.
#[derive(Default)]
pub struct ListLay {
    pub rows: Vec<Row>,
    heads: Vec<Head>,
    title: String,
    empty: Empty,
    /// Where the empty state goes, in the content.
    empty_y: Option<f32>,
    /// The agenda's "Show more days" button, in the content.
    more_y: Option<f32>,
    lead: f32,
    meta: bool,
    pub h: f32,
}

#[derive(Default)]
pub struct GridLay {
    pub days: Vec<NaiveDate>,
    gutter: f32,
    col_w: f32,
    head_h: f32,
    strip_h: f32,
    wd: Vec<String>,
    nums: Vec<String>,
    hours: Vec<String>,
    bars: Vec<Bar>,
    segs: Vec<Segment>,
    seg_time: Vec<String>,
    narrow_heads: bool,
    /// "ALL DAY", on two lines when the gutter is too narrow for one.
    all_day: (String, String),
}

impl GridLay {
    fn hours_top(&self) -> f32 {
        HEADER + self.head_h + self.strip_h
    }

    fn col_x(&self, i: usize) -> f32 {
        self.gutter + i as f32 * self.col_w
    }

    fn col_at(&self, x: f32) -> usize {
        (((x - self.gutter) / self.col_w.max(1.0)).floor().max(0.0) as usize).min(self.days.len().saturating_sub(1))
    }
}

fn line_color() -> Color {
    theme::current().color("control.separator")
}

// ---------- Month ----------

pub fn layout_month(c: &mut Cal) {
    let body = c.body();
    let w = body.2;
    let stacked = c.panes.is_stacked();
    let d = c.selected;
    let grid = model::month_grid(d.year(), d.month(), c.ws);
    let weeks = (grid.len() / 7).max(1);
    let m = &mut c.month;
    m.hero_h = HERO_H;
    m.title = model::month_name(d.month()).to_string();
    m.meta = d.year().to_string();
    m.labels = model::weekday_order(c.ws).iter().map(|&i| model::weekday_name(i).to_uppercase()).collect();
    m.dots = w <= DOTS_MAX;
    m.pad = if stacked { 4.0 } else { 8.0 };
    let min_row = if stacked { CELL_MIN_NARROW } else { CELL_MIN };
    let top = HERO_H + WEEKDAYS_H;
    let fill = ((body.3 - top) / weeks as f32).floor();
    let base = min_row.max(fill);
    let col_w = w / 7.0;
    m.cells.clear();
    let mut y = top;
    let mut on_day = std::mem::take(&mut c.scratch);
    for week in 0..weeks {
        // A row grows to its busiest day (LiteAura's `minmax(84px, 1fr)`).
        let mut need = 0.0_f32;
        let first = m.cells.len();
        for col in 0..7 {
            let date = grid[week * 7 + col];
            model::items_on(&c.items, date, &mut on_day);
            let shown = on_day.len().min(CHIPS_MAX);
            let more = on_day.len() - shown;
            let chips_h = if m.dots {
                if shown > 0 {
                    4.0 + 5.0
                } else {
                    0.0
                }
            } else {
                let lines = shown + (more > 0) as usize;
                lines as f32 * lite_ui::theme::line(CHIP_LINE) + lines.saturating_sub(1) as f32 * CHIP_GAP + if lines > 0 { 6.0 } else { 0.0 }
            };
            need = need.max(2.0 * m.pad + NUM_H + chips_h);
            let x0 = (col as f32 * col_w).round();
            let x1 = ((col + 1) as f32 * col_w).round();
            m.cells.push(Cell {
                date,
                r: (x0, y, x1 - x0, 0.0),
                other: date.month() != d.month(),
                num: date.day().to_string(),
                chips: on_day[..shown].to_vec(),
                more: if more > 0 && !m.dots { format!("+{more}") } else { String::new() },
            });
        }
        let row_h = base.max(need.ceil());
        for cell in &mut m.cells[first..] {
            cell.r.3 = row_h;
        }
        y += row_h;
    }
    m.detail_top = y;
    m.content_h = y;
    layout_detail(c, &mut on_day);
    if !stacked {
        c.month.content_h = c.month.detail_top + c.detail.h;
    }
    c.scratch = on_day;
    c.scroll.layout(c.month.content_h, body.3);
    c.detail_scroll.layout(c.detail.h, body.3);
}

/// The selected day's events. Wide, they follow the grid in its scroll (a head
/// with the date first); narrow, they are a pane whose head is the bar.
fn layout_detail(c: &mut Cal, on_day: &mut Vec<usize>) {
    let w = c.w;
    let stacked = c.panes.is_stacked();
    let day = c.selected;
    model::items_on(&c.items, day, on_day);
    let l = &mut c.detail;
    l.title = model::day_label(day, true);
    l.heads.clear();
    l.rows.clear();
    l.lead = if w <= DOTS_MAX { 76.0 } else { 104.0 };
    l.meta = w > DOTS_MAX;
    l.more_y = None;
    let mut y = if stacked { 0.0 } else { 22.0 + 24.0 + 10.0 };
    for &i in on_day.iter() {
        l.rows.push(row_for(&c.items[i], i, day, y, &c.calendars));
        y += ROW_H;
    }
    fit_lead(l, &c.text);
    l.empty_y = None;
    if on_day.is_empty() {
        let body = i18n::t("plugin.calendar.empty.noEventsBody");
        let eh = l.empty.layout(&c.text, body, w);
        l.empty_y = Some(y + 28.0);
        y += 28.0 + eh + 24.0;
    }
    l.h = y + 12.0;
}

fn row_for(it: &Item, i: usize, day: NaiveDate, y: f32, cals: &[store::Calendar]) -> Row {
    let desc = it.description.lines().next().unwrap_or("").trim();
    let rec = if it.recurring { model::recurrence_text(&it.rrule) } else { String::new() };
    let sub = match (desc.is_empty(), rec.is_empty()) {
        (false, false) => format!("{desc} · {rec}"),
        (false, true) => desc.to_string(),
        (true, false) => rec,
        (true, true) => String::new(),
    };
    let read_only = cals.iter().find(|c| c.id == it.calendar_id).is_some_and(|c| c.read_only);
    Row { item: i, y, time: model::fmt_time(it, day).to_uppercase(), sub, tools: !read_only }
}

pub fn paint_month(c: &mut Cal, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    let body = c.body();
    let th = theme::current();
    let off = (c.scroll.offset()).round();
    let top = body.1 - off;
    let w = body.2;
    let m = &c.month;
    let muted = th.color("palette.muted");
    let line = line_color();
    // The large title.
    if cv.visible(0.0, top, w, HERO_H) {
        editorial::large_title(cv, &mut c.text, 18.0, top + 14.0 + 36.0, w - 36.0, &m.title, &m.meta);
    }
    // The weekday row.
    let wy = top + HERO_H;
    if cv.visible(0.0, wy, w, WEEKDAYS_H) {
        fill_rect(cv, 0.0, wy, w, 1.0, line);
        fill_rect(cv, 0.0, wy + WEEKDAYS_H - 1.0, w, 1.0, line);
        let col_w = w / 7.0;
        for (i, l) in m.labels.iter().enumerate() {
            c.text.draw_fit(cv, l, (i as f32 * col_w + 10.0).round(), (wy + 19.0).round(), 10.5, Weight::Mono, muted, col_w - 14.0);
        }
    }
    let ink = th.color("palette.text");
    let on_ink = th.color("palette.panel");
    let selected_fill = data::selected_fill();
    let drop = c.drag.as_ref().filter(|d| d.active).and_then(|d| d.over);
    let accent = th.color("palette.accent");
    for (ci, cell) in m.cells.iter().enumerate() {
        let r = (cell.r.0, cell.r.1 - off + body.1, cell.r.2, cell.r.3);
        if r.1 + r.3 < body.1 || r.1 > body.1 + body.3 {
            continue;
        }
        hits.push((r, Hit::Cell(ci as u16)));
        let pad = m.pad;
        let chip_top = r.1 + pad + NUM_H + 6.0;
        if !m.dots {
            for k in 0..cell.chips.len() {
                let cy = chip_top + k as f32 * (lite_ui::theme::line(CHIP_LINE) + CHIP_GAP);
                hits.push(((r.0 + pad - 2.0, cy - 1.0, r.2 - 2.0 * pad + 4.0, lite_ui::theme::line(CHIP_LINE) + 2.0), Hit::Chip(ci as u16, k as u8)));
            }
        }
        if !cv.visible(r.0, r.1, r.2, r.3) {
            continue;
        }
        if cell.date == c.selected {
            fill_rect(cv, r.0, r.1, r.2, r.3, selected_fill);
        } else if !cell.other {
            widgets::highlight(cv, r, 0.0, 0.06, c.fx.get(Hit::Cell(ci as u16)));
        }
        if drop == Some(ci) {
            fill_rect(cv, r.0, r.1, r.2, r.3, fade(accent, 0.14));
        }
        // The hairlines between cells.
        if (ci + 1) % 7 != 0 {
            fill_rect(cv, r.0 + r.2 - 1.0, r.1, 1.0, r.3, line);
        }
        fill_rect(cv, r.0, r.1 + r.3 - 1.0, r.2, 1.0, line);
        let dim = if cell.other { 0.45 } else { 1.0 };
        let nw = (c.text.width(&cell.num, 11.5, Weight::Mono) + 12.0).max(24.0);
        let nx = r.0 + pad - 4.0;
        let ny = r.1 + pad - 2.0;
        let num_color = if cell.date == c.today {
            fill_rrect(cv, nx, ny, nw, NUM_H, NUM_H / 2.0, ink);
            on_ink
        } else {
            fade(th.color("palette.text"), 0.72 * dim)
        };
        c.text.draw_center(cv, &cell.num, nx + nw / 2.0, (ny + NUM_H / 2.0 + 4.0).round(), 11.5, Weight::Mono, num_color);
        let chip_dim = if cell.other { 0.6 } else { 1.0 };
        if m.dots {
            let mut x = r.0 + pad + 2.5;
            let y = chip_top - 6.0 + 4.0 + 2.5;
            for &i in &cell.chips {
                fill_circle(cv, x, y, 2.5, fade(c.items[i].color, chip_dim));
                x += 9.0;
            }
            continue;
        }
        for (k, &i) in cell.chips.iter().enumerate() {
            let it = &c.items[i];
            let cy = chip_top + k as f32 * (lite_ui::theme::line(CHIP_LINE) + CHIP_GAP);
            if it.multi_day() {
                // A span: tinted from edge to edge between its days.
                let first = cell.date == it.date;
                let last = cell.date == it.end_date;
                let x0 = if first { r.0 + pad - 4.0 } else { r.0 };
                let x1 = if last { r.0 + r.2 - pad + 4.0 } else { r.0 + r.2 };
                let rad = if first && last { 4.0 } else { 0.0 };
                fill_rrect(cv, x0, cy - 1.0, x1 - x0, lite_ui::theme::line(CHIP_LINE) + 1.0, rad, fade(it.color, 0.16 * chip_dim));
            }
            let hv = c.fx.get(Hit::Chip(ci as u16, k as u8));
            fill_circle(cv, r.0 + pad + 2.5, cy + lite_ui::theme::line(CHIP_LINE) / 2.0, 2.5, fade(it.color, chip_dim));
            let col = fade(mix(th.color("palette.text"), muted, 0.25 - 0.25 * hv), chip_dim);
            c.text.draw_fit(cv, &it.title, r.0 + pad + 11.0, (cy + 11.0).round(), 11.5, Weight::Regular, col, r.2 - 2.0 * pad - 11.0);
        }
        if !cell.more.is_empty() {
            let cy = chip_top + cell.chips.len() as f32 * (lite_ui::theme::line(CHIP_LINE) + CHIP_GAP);
            c.text.draw(cv, &cell.more, r.0 + pad, (cy + 10.5).round(), 10.0, Weight::Mono, fade(muted, chip_dim));
        }
    }
    if !c.panes.is_stacked() {
        let dy = top + m.detail_top;
        paint_list(c, cv, hits, List::Detail, dy);
    }
}

/// The day's events as the narrow window's pane.
pub fn paint_detail_pane(c: &mut Cal, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    let body = c.body();
    let top = body.1 - c.detail_scroll.offset().round();
    paint_list(c, cv, hits, List::Detail, top);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum List {
    Detail,
    Agenda,
}

/// Paints the day's events or the agenda whose content starts at `top`.
fn paint_list(c: &mut Cal, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>, which: List, top: f32) {
    let body = c.body();
    let w = body.2;
    let th = theme::current();
    let fg = th.color("palette.text");
    let muted = th.color("palette.muted");
    let line = line_color();
    let l = if which == List::Detail { &c.detail } else { &c.agenda };
    let stacked_detail = which == List::Detail && c.panes.is_stacked();
    if which == List::Detail && !stacked_detail && cv.visible(0.0, top, w, 56.0) {
        c.text.draw_fit(cv, &l.title, PAD_X, (top + 22.0 + 18.0).round(), 20.0, Weight::Medium, fg, w - 2.0 * PAD_X);
        fill_rect(cv, 0.0, top + 55.0, w, 1.0, line);
    }
    for h in &l.heads {
        let y = top + h.y;
        if !cv.visible(0.0, y, w, 46.0) {
            continue;
        }
        let pad = if w <= DOTS_MAX { 14.0 } else { PAD_X };
        let base = (y + 18.0 + 15.0).round();
        let end = c.text.draw_fit(cv, &h.label, pad, base, 17.0, Weight::Medium, fg, w - 2.0 * pad);
        c.text.draw_fit(cv, &h.meta, end + 12.0, base, 10.5, Weight::Mono, muted, (w - pad - end - 12.0).max(0.0));
        fill_rect(cv, 0.0, y + 45.0, w, 1.0, line);
    }
    for (n, row) in l.rows.iter().enumerate() {
        let r = (0.0, top + row.y, w, ROW_H);
        if r.1 + r.3 < HEADER || r.1 > body.1 + body.3 {
            continue;
        }
        let n = n as u16;
        hits.push((r, Hit::Row(n)));
        let tools_x = w - PAD_X - if row.tools { 2.0 * TOOL + 6.0 } else { 0.0 };
        if row.tools {
            hits.push(((tools_x, r.1 + 10.0, TOOL, TOOL), Hit::RowEdit(n)));
            hits.push(((tools_x + TOOL + 6.0, r.1 + 10.0, TOOL, TOOL), Hit::RowDelete(n)));
        }
        if !cv.visible(r.0, r.1, r.2, r.3) {
            continue;
        }
        let it = &c.items[row.item];
        data::row_hover(cv, (4.0, r.1 + 2.0, w - 8.0, ROW_H - 4.0), c.fx.get(Hit::Row(n)));
        // The calendar's colour, as LiteAura's inset bar.
        fill_rect(cv, 0.0, r.1, 3.0, ROW_H - 1.0, it.color);
        c.text.draw_fit(cv, &row.time, PAD_X, (r.1 + ROW_H / 2.0 + 4.0).round(), 11.0, Weight::Mono, muted, l.lead - 8.0);
        let mut x = PAD_X + l.lead;
        if it.recurring {
            icons::repeat(cv, x + 6.0, r.1 + ROW_H / 2.0 - if row.sub.is_empty() { 0.0 } else { 8.0 }, 12.0, fade(fg, 0.7));
            x += 16.0;
        }
        let meta_w = if l.meta && !it.location.is_empty() { (c.text.width(&it.location, 12.0, Weight::Regular) + 12.0).min(w * 0.32) } else { 0.0 };
        let max = (tools_x - 8.0 - meta_w - x).max(0.0);
        editorial::two_lines(cv, &mut c.text, x, r.1, ROW_H, &it.title, &row.sub, fg, max);
        if meta_w > 0.0 {
            c.text.draw_fit(cv, &it.location, tools_x - 8.0 - meta_w + 12.0, (r.1 + ROW_H / 2.0 + 4.0).round(), 12.0, Weight::Regular, muted, meta_w - 12.0);
        }
        if row.tools {
            let cy = r.1 + ROW_H / 2.0;
            button::tool_button(cv, tools_x + TOOL / 2.0, cy, TOOL, icons::pencil, muted, c.fx.get(Hit::RowEdit(n)));
            let dh = c.fx.get(Hit::RowDelete(n));
            button::tool_button(cv, tools_x + TOOL * 1.5 + 6.0, cy, TOOL, icons::trash, mix(muted, th.color("palette.danger"), dh), dh);
        }
        fill_rect(cv, PAD_X, r.1 + ROW_H - 1.0, w - 2.0 * PAD_X, 1.0, line);
    }
    if let Some(ey) = l.empty_y {
        let (title, body_text) = if which == List::Agenda {
            ("plugin.calendar.empty.noUpcoming", "plugin.calendar.empty.noEventsBody")
        } else {
            ("plugin.calendar.empty.noEvents", "plugin.calendar.empty.noEventsBody")
        };
        l.empty.paint(cv, &mut c.text, (0.0, top + ey, w, 120.0), icons::calendar, i18n::t(title), i18n::t(body_text));
    }
    if let Some(my) = l.more_y {
        let cy = top + my + 28.0;
        let r = (w / 2.0 - 18.0, cy - 18.0, 36.0, 36.0);
        hits.push((r, Hit::AgendaMore));
        button::tool_button(cv, w / 2.0, cy, 36.0, icons::chevron_down, muted, c.fx.get(Hit::AgendaMore));
    }
}

// ---------- Agenda ----------

/// Narrow, the time column takes the width of its longest time (LiteAura's
/// lead is as wide as its text); wide, it stays a fixed column.
fn fit_lead(l: &mut ListLay, text: &Text) {
    if l.meta {
        return;
    }
    let widest = l.rows.iter().map(|r| text.width(&r.time, 11.0, Weight::Mono)).fold(0.0, f32::max);
    l.lead = (widest + 16.0).clamp(48.0, 104.0).ceil();
}

pub fn layout_agenda(c: &mut Cal) {
    let body = c.body();
    let w = body.2;
    let (from, to) = (c.selected, model::add_days(c.selected, c.agenda_days - 1));
    let groups = model::agenda_days(&c.items, from, to);
    let today = c.today;
    let tomorrow = model::add_days(today, 1);
    let l = &mut c.agenda;
    l.rows.clear();
    l.heads.clear();
    l.lead = if w <= DOTS_MAX { 76.0 } else { 104.0 };
    l.meta = w > DOTS_MAX;
    let mut y = 0.0;
    for (day, list) in &groups {
        let label = if *day == today {
            i18n::t("plugin.calendar.toolbar.today").to_string()
        } else if *day == tomorrow {
            i18n::t("plugin.calendar.agenda.tomorrow").to_string()
        } else {
            model::day_label(*day, false)
        };
        let first = if *day == today || *day == tomorrow { model::day_label(*day, false) } else { day.year().to_string() };
        let count = i18n::tp("plugin.calendar.count.events", list.len() as i64, &[]);
        l.heads.push(Head { y, label, meta: format!("{first} · {count}").to_uppercase() });
        y += 46.0;
        for &i in list {
            l.rows.push(row_for(&c.items[i], i, *day, y, &c.calendars));
            y += ROW_H;
        }
    }
    l.empty_y = None;
    if groups.is_empty() {
        let eh = l.empty.layout(&c.text, i18n::t("plugin.calendar.empty.noEventsBody"), w);
        l.empty_y = Some(y + 40.0);
        y += 40.0 + eh + 12.0;
    }
    fit_lead(l, &c.text);
    l.more_y = Some(y + 12.0);
    y += 12.0 + 56.0 + 12.0;
    l.h = y;
    c.scroll.layout(y, body.3);
}

pub fn paint_agenda(c: &mut Cal, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    let top = HEADER - c.scroll.offset().round();
    paint_list(c, cv, hits, List::Agenda, top);
}

// ---------- Week and day ----------

pub fn layout_grid(c: &mut Cal) {
    let body = c.body();
    let w = body.2;
    let (from, n) = if c.view == View::Day { (c.selected, 1) } else { c.week_span() };
    let g = &mut c.grid;
    g.days = (0..n).map(|i| model::add_days(from, i)).collect();
    g.gutter = if w <= DOTS_MAX { 40.0 } else { 52.0 };
    g.col_w = ((w - g.gutter) / n as f32).max(1.0);
    g.narrow_heads = w <= DOTS_MAX;
    g.head_h = if g.narrow_heads { 44.0 } else { 32.0 };
    g.wd = g.days.iter().map(|d| model::weekday_name(model::weekday0(*d)).to_uppercase()).collect();
    g.nums = g.days.iter().map(|d| d.day().to_string()).collect();
    let label = i18n::t("plugin.calendar.event.allDay").to_uppercase();
    g.all_day = match label.split_once(' ') {
        Some((a, b)) if c.text.width(&label, 9.5, Weight::Mono) > g.gutter - 8.0 => (a.to_string(), b.to_string()),
        _ => (label, String::new()),
    };
    if g.hours.is_empty() {
        g.hours = (1..24).map(|h| format!("{h:02}:00")).collect();
    }
    g.bars = model::strip_bars(&c.items, &g.days);
    let lanes = g.bars.iter().map(|b| b.lane + 1).max().unwrap_or(1);
    g.strip_h = (6.0 + lanes as f32 * (LANE_H + 2.0)).clamp(if g.all_day.1.is_empty() { 26.0 } else { 30.0 }, STRIP_MAX);
    let mut segs = model::timed_segments(&c.items, &g.days);
    // Columns per day.
    segs.sort_by_key(|s| s.day);
    let mut i = 0;
    while i < segs.len() {
        let day = segs[i].day;
        let j = segs[i..].iter().position(|s| s.day != day).map_or(segs.len(), |k| i + k);
        model::layout_columns(&mut segs[i..j]);
        i = j;
    }
    g.seg_time = segs.iter().map(|s| model::fmt_time(&c.items[s.item], g.days[s.day])).collect();
    g.segs = segs;
    let view = body.3 - g.head_h - g.strip_h;
    c.grid_scroll.layout(24.0 * HOUR, view.max(0.0));
    if !c.grid_scrolled {
        c.grid_scrolled = true;
        c.grid_scroll.jump(7.0 * HOUR - 8.0);
    }
}

/// The rectangle of a time grid segment on the screen.
fn seg_rect(g: &GridLay, s: &Segment, off: f32) -> R {
    let top = g.hours_top() - off;
    let x = g.col_x(s.day);
    let cw = g.col_w / s.cols as f32;
    let y = top + s.start as f32 / 60.0 * HOUR;
    let h = ((s.end - s.start) as f32 / 60.0 * HOUR - 2.0).max(18.0);
    (x + s.col as f32 * cw + 1.0, y, cw - 3.0, h)
}

fn paint_block(cv: &mut Canvas, text: &mut Text, r: R, it: &Item, time: &str, hover: f32, lifted: bool) {
    let th = theme::current();
    let bg = th.color("palette.panel");
    if lifted {
        shadow(cv, r.0, r.1, r.2, r.3, 6.0, 4, 0.2, 4.0);
    }
    fill_rrect(cv, r.0, r.1, r.2, r.3, 6.0, mix(bg, it.color, 0.22 + 0.10 * hover));
    fill_rrect(cv, r.0, r.1, 3.0, r.3, 1.5, it.color);
    let fg = th.color("palette.text");
    let sub = mix(fg, th.color("palette.muted"), 0.5);
    let x = r.0 + 7.0;
    let max = (r.2 - 10.0).max(0.0);
    let short = r.3 < 45.0 / 60.0 * HOUR;
    if short {
        let base = (r.1 + r.3.min(20.0) / 2.0 + 4.5).round();
        let end = text.draw_fit(cv, &it.title, x, base, 12.0, Weight::Medium, fg, max);
        if end + 6.0 < r.0 + r.2 - 4.0 {
            text.draw_fit(cv, time, end + 6.0, base, 10.0, Weight::Mono, sub, r.0 + r.2 - end - 10.0);
        }
        return;
    }
    text.draw_fit(cv, &it.title, x, (r.1 + 15.0).round(), 12.0, Weight::Medium, fg, max);
    text.draw_fit(cv, time, x, (r.1 + 28.0).round(), 10.0, Weight::Mono, sub, max);
    if !it.location.is_empty() && r.3 > 44.0 {
        text.draw_fit(cv, &it.location, x, (r.1 + 40.0).round(), 10.0, Weight::Mono, sub, max);
    }
}

pub fn paint_grid(c: &mut Cal, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    let body = c.body();
    let w = body.2;
    let th = theme::current();
    let line = line_color();
    let muted = th.color("palette.muted");
    let fg = th.color("palette.text");
    let off = c.grid_scroll.offset().round();
    let g = &c.grid;
    let top = g.hours_top();
    let grid_top = top - off;
    let n = g.days.len();
    // Hours: columns, lines, events.
    for (i, day) in g.days.iter().enumerate() {
        let x = g.col_x(i);
        hits.push(((x, top, g.col_w, body.1 + body.3 - top), Hit::Col(i as u8)));
        if *day == c.today && cv.visible(x, top, g.col_w, body.3) {
            fill_rect(cv, x, top, g.col_w, body.1 + body.3 - top, fade(th.color("palette.accent"), 0.04));
        }
        fill_rect(cv, x, top, 1.0, body.1 + body.3 - top, line);
    }
    for h in 1..24 {
        let y = (grid_top + h as f32 * HOUR).round();
        if y < top || y > body.1 + body.3 {
            continue;
        }
        fill_rect(cv, g.gutter, y, w - g.gutter, 1.0, line);
        c.text.draw_right(cv, &g.hours[h - 1], g.gutter - 6.0, y + 3.5, 10.0, Weight::Mono, muted);
    }
    let dragged = c.drag.as_ref().filter(|d| d.active).map(|d| d.item);
    for (k, s) in g.segs.iter().enumerate() {
        let r = seg_rect(g, s, off);
        if r.1 + r.3 < top || r.1 > body.1 + body.3 {
            continue;
        }
        let it = &c.items[s.item];
        hits.push((r, Hit::Seg(k as u16)));
        let last_day = g.days[s.day] == it.end_date;
        let read_only = it.read_only;
        if last_day && !read_only {
            hits.push(((r.0, r.1 + r.3 - 7.0, r.2, 7.0), Hit::SegEdge(k as u16)));
        }
        if !cv.visible(r.0, r.1, r.2, r.3) {
            continue;
        }
        let hv = c.fx.get(Hit::Seg(k as u16)).max(c.fx.get(Hit::SegEdge(k as u16)));
        if dragged == Some(s.item) {
            fill_rrect(cv, r.0, r.1, r.2, r.3, 6.0, fade(it.color, 0.12));
            continue;
        }
        paint_block(cv, &mut c.text, r, it, &g.seg_time[k], hv, false);
        if last_day && !read_only && hv > 0.0 {
            fill_rrect(cv, r.0 + r.2 / 2.0 - 9.0, r.1 + r.3 - 4.0, 18.0, 2.0, 1.0, fade(it.color, 0.8 * hv));
        }
    }
    // The current time.
    if let Some(i) = g.days.iter().position(|d| *d == c.today) {
        let now = Local::now();
        let y = grid_top + (now.hour() * 60 + now.minute()) as f32 / 60.0 * HOUR;
        if y >= top && y <= body.1 + body.3 {
            let red = th.color("palette.danger");
            let x = g.col_x(i);
            fill_rect(cv, x, y - 1.0, g.col_w, 2.0, red);
            fill_circle(cv, x, y, 4.0, red);
        }
    }
    // The all-day strip, over the hours.
    let sy = HEADER + g.head_h;
    let strip = (0.0, sy, w, g.strip_h);
    hits.push(((g.gutter, sy, w - g.gutter, g.strip_h), Hit::Strip));
    if cv.visible(strip.0, strip.1, strip.2, strip.3) {
        fill_rect(cv, 0.0, sy, w, g.strip_h, th.color("palette.panel"));
        fill_rect(cv, 0.0, sy + g.strip_h - 1.0, w, 1.0, line);
        c.text.draw_right(cv, &g.all_day.0, g.gutter - 6.0, sy + 6.0 + 8.0, 9.5, Weight::Mono, muted);
        if !g.all_day.1.is_empty() {
            c.text.draw_right(cv, &g.all_day.1, g.gutter - 6.0, sy + 6.0 + 19.0, 9.5, Weight::Mono, muted);
        }
    }
    for (k, b) in g.bars.iter().enumerate() {
        let y = sy + 3.0 + b.lane as f32 * (LANE_H + 2.0);
        if y + LANE_H > sy + g.strip_h {
            continue;
        }
        let x0 = g.col_x(b.first) + 2.0;
        let x1 = g.col_x(b.last + 1) - 2.0;
        let r = (x0, y, x1 - x0, LANE_H);
        hits.push((r, Hit::Bar(k as u16)));
        if !cv.visible(r.0, r.1, r.2, r.3) {
            continue;
        }
        let it = &c.items[b.item];
        let hv = c.fx.get(Hit::Bar(k as u16));
        fill_rrect(cv, r.0, r.1, r.2, r.3, 5.0, mix(th.color("palette.panel"), it.color, 0.22 + 0.10 * hv));
        fill_rrect(cv, r.0, r.1, 3.0, r.3, 1.5, it.color);
        c.text.draw_fit(cv, &it.title, r.0 + 7.0, r.1 + 14.0, 11.5, Weight::Regular, fg, r.2 - 12.0);
    }
    // The day heads.
    let hy = HEADER;
    if cv.visible(0.0, hy, w, g.head_h) {
        fill_rect(cv, 0.0, hy, w, g.head_h, th.color("palette.panel"));
        fill_rect(cv, 0.0, hy + g.head_h - 1.0, w, 1.0, line);
    }
    let pill = th.color("palette.text");
    let on_pill = th.color("palette.panel");
    for i in 0..n {
        let x = g.col_x(i);
        let r = (x, hy, g.col_w, g.head_h - 1.0);
        hits.push((r, Hit::DayHead(i as u8)));
        if !cv.visible(r.0, r.1, r.2, r.3) {
            continue;
        }
        let day = g.days[i];
        if day == c.selected && c.view == View::Week {
            fill_rect(cv, r.0, r.1, r.2, r.3, data::selected_fill());
        }
        widgets::highlight(cv, r, 0.0, 0.06, c.fx.get(Hit::DayHead(i as u8)));
        let nw = (c.text.width(&g.nums[i], 13.0, Weight::Mono) + 12.0).max(24.0);
        let wdw = c.text.width(&g.wd[i], 10.5, Weight::Mono);
        let (wx, wy, nx, ny) = if g.narrow_heads {
            (x + (g.col_w - wdw) / 2.0, hy + 16.0, x + (g.col_w - nw) / 2.0, hy + 20.0)
        } else {
            let total = wdw + 6.0 + nw;
            let x0 = x + (g.col_w - total) / 2.0;
            (x0, hy + 20.0, x0 + wdw + 6.0, hy + 6.0)
        };
        c.text.draw(cv, &g.wd[i], wx.round(), wy.round(), 10.5, Weight::Mono, muted);
        let numc = if day == c.today {
            fill_rrect(cv, nx, ny, nw, 19.0, 9.5, pill);
            on_pill
        } else {
            fg
        };
        c.text.draw_center(cv, &g.nums[i], nx + nw / 2.0, (ny + 14.0).round(), 13.0, Weight::Mono, numc);
    }
}

// ---------- Presses ----------

pub fn press(c: &mut Cal, cx: &mut Cx<Cal>, hit: Hit, x: f32, y: f32) {
    match hit {
        Hit::Cell(i) => {
            let Some(date) = c.month.cells.get(i as usize).map(|cell| cell.date) else { return };
            if c.double(hit) {
                c.open_new(date, "", "", false);
                c.mark_all(cx);
            } else {
                c.select(cx, date, true);
            }
        }
        Hit::Row(i) | Hit::RowEdit(i) => {
            if let Some(it) = list_item(c, i) {
                c.open_edit(&it);
                c.mark_all(cx);
            }
        }
        Hit::RowDelete(i) => {
            if let Some(it) = list_item(c, i) {
                c.delete_item(cx, &it);
            }
        }
        Hit::DayHead(i) => {
            let Some(&day) = c.grid.days.get(i as usize) else { return };
            if c.view == View::Week {
                c.selected = day;
                c.set_view(cx, View::Day);
            } else {
                c.select(cx, day, false);
            }
        }
        Hit::Bar(i) => {
            if let Some(it) = c.grid.bars.get(i as usize).map(|b| c.items[b.item].clone()) {
                c.open_edit(&it);
                c.mark_all(cx);
            }
        }
        Hit::Strip => {
            if c.double(hit) {
                let day = c.grid.days[c.grid.col_at(x)];
                c.open_new(day, "", "", true);
                c.mark_all(cx);
            }
        }
        Hit::Col(i) => {
            let Some(&day) = c.grid.days.get(i as usize) else { return };
            let minutes = minutes_at(c, y) - 15.0;
            let start = model::snap(minutes, 30).clamp(0, model::DAY_MINUTES - 60);
            c.open_new(day, &model::hhmm(start), &model::hhmm(start + 60), false);
            c.mark_all(cx);
        }
        Hit::AgendaMore => {
            c.agenda_days += crate::AGENDA_STEP;
            c.load();
            c.mark_all(cx);
        }
        _ => {}
    }
}

fn list_item(c: &Cal, i: u16) -> Option<Item> {
    let l = if c.view == View::Agenda { &c.agenda } else { &c.detail };
    l.rows.get(i as usize).map(|r| c.items[r.item].clone())
}

/// The minute of the day at screen y on the time grid.
fn minutes_at(c: &Cal, y: f32) -> f32 {
    (y - c.grid.hours_top() + c.grid_scroll.offset()) / HOUR * 60.0
}

// ---------- Dragging ----------

pub fn start_drag(c: &mut Cal, h: Hit, x: f32, y: f32) {
    let (item, from, grab) = match h {
        Hit::Chip(ci, k) => {
            let Some(cell) = c.month.cells.get(ci as usize) else { return };
            let Some(&item) = cell.chips.get(k as usize) else { return };
            (item, cell.date, 0.0)
        }
        Hit::Seg(k) | Hit::SegEdge(k) => {
            let Some(s) = c.grid.segs.get(k as usize) else { return };
            (s.item, c.grid.days[s.day], minutes_at(c, y) - s.start as f32)
        }
        _ => return,
    };
    c.drag = Some(Drag { hit: h, item, start: (x, y), active: false, grab, from, patch: None, over: None, pointer: (x, y), label: String::new() });
}

pub fn drag_to(c: &mut Cal, cx: &mut Cx<Cal>, x: f32, y: f32) {
    let minutes = minutes_at(c, y);
    let col = c.grid.col_at(x);
    let over = c.month.cells.iter().position(|cell| {
        let off = c.scroll.offset().round();
        inside((cell.r.0, cell.r.1 - off + HEADER, cell.r.2, cell.r.3), x, y)
    });
    let Some(d) = &mut c.drag else { return };
    d.pointer = (x, y);
    let it = &c.items[d.item];
    if !d.active {
        let far = (x - d.start.0).hypot(y - d.start.1) > DRAG_THRESHOLD;
        if !far || it.read_only {
            return;
        }
        d.active = true;
    }
    d.patch = match d.hit {
        Hit::Chip(..) => {
            d.over = over;
            over.and_then(|o| c.month.cells.get(o)).filter(|cell| cell.date != d.from).map(|cell| model::move_to_day(it, model::add_days(it.date, model::days_between(d.from, cell.date))))
        }
        Hit::Seg(_) => c.grid.days.get(col).map(|day| model::move_to_time(it, *day, minutes - d.grab)),
        Hit::SegEdge(_) => Some(model::resize_to(it, minutes)),
        _ => None,
    };
    c.mark_all(cx);
}

pub fn end_drag(c: &mut Cal, cx: &mut Cx<Cal>, x: f32, y: f32) {
    let Some(d) = c.drag.take() else { return };
    let it = c.items[d.item].clone();
    if !d.active {
        match d.hit {
            // A plain click on a chip is a click on its day.
            Hit::Chip(ci, _) => press(c, cx, Hit::Cell(ci), x, y),
            _ => {
                c.open_edit(&it);
                c.mark_all(cx);
            }
        }
        return;
    }
    match d.patch {
        Some(p) => c.change_item(cx, &it, p),
        None => c.mark_all(cx),
    }
}

/// What a drag shows: a ghost chip by the pointer (month) or the event at its
/// new place (time grid).
pub fn paint_drag(c: &mut Cal, cv: &mut Canvas) {
    let Some(d) = c.drag.as_mut().filter(|d| d.active) else { return };
    let it = &c.items[d.item];
    let th = theme::current();
    match d.hit {
        Hit::Chip(..) => {
            let w = (c.text.width(&it.title, 11.5, Weight::Regular) + 30.0).min(220.0);
            let r = (d.pointer.0 + 8.0, d.pointer.1 + 8.0, w, 22.0);
            shadow(cv, r.0, r.1, r.2, r.3, 6.0, 4, 0.2, 4.0);
            fill_rrect(cv, r.0, r.1, r.2, r.3, 6.0, th.color("palette.panel"));
            fill_circle(cv, r.0 + 11.0, r.1 + 11.0, 2.5, it.color);
            c.text.draw_fit(cv, &it.title, r.0 + 19.0, r.1 + 15.0, 11.5, Weight::Regular, th.color("palette.text"), r.2 - 26.0);
        }
        Hit::Seg(_) | Hit::SegEdge(_) => {
            let Some(p) = &d.patch else { return };
            let g = &c.grid;
            let start_date = p.date.as_deref().and_then(model::parse_date).unwrap_or(d.from);
            let col = g.days.iter().position(|x| *x == start_date).unwrap_or_else(|| g.days.iter().position(|x| *x == d.from).unwrap_or(0));
            let start = p.start_time.as_deref().or(Some(it.start_time.as_str())).and_then(model::minutes_of).unwrap_or(0);
            let end_same_day = p.end_date.as_deref().and_then(model::parse_date).is_none_or(|e| e == start_date);
            let end = if end_same_day { p.end_time.as_deref().and_then(model::minutes_of).unwrap_or(start + 60) } else { model::DAY_MINUTES };
            let seg = Segment { item: d.item, day: col, start, end: end.max(start + 15), col: 0, cols: 1 };
            let r = seg_rect(g, &seg, c.grid_scroll.offset().round());
            use std::fmt::Write;
            d.label.clear();
            let _ = write!(d.label, "{:02}:{:02}–{}", start / 60, start % 60, p.end_time.as_deref().unwrap_or(&it.end_time));
            paint_block(cv, &mut c.text, r, it, &d.label, 1.0, true);
        }
        _ => {}
    }
}

// ---------- Small dialogs ----------

const DIALOG_BUTTON_H: f32 = 34.0;

/// Cancel and the main button at the end of a dialog's body: their rectangles.
fn dialog_buttons(text: &Text, body: R, y: f32, ok: &Button) -> (R, R) {
    let cancel = Button::new(i18n::t("plugin.calendar.dialog.cancel"), ButtonKind::Ghost).icon(icons::close).size(13.5);
    let wo = ok.width(text);
    let wc = cancel.width(text);
    let right = body.0 + body.2;
    let ok_r = (right - wo, y, wo, DIALOG_BUTTON_H);
    (ok_r, (ok_r.0 - 8.0 - wc, y, wc, DIALOG_BUTTON_H))
}

fn paint_dialog_buttons(cv: &mut Canvas, text: &mut Text, ok: &Button, ok_r: R, cancel_r: R, hits: &mut Vec<(R, Hit)>, hover: &dyn Fn(LHit) -> f32) {
    hits.push((cancel_r, Hit::L(LHit::Button(0))));
    hits.push((ok_r, Hit::L(LHit::Button(1))));
    Button::new(i18n::t("plugin.calendar.dialog.cancel"), ButtonKind::Ghost).icon(icons::close).size(13.5).paint(cv, text, cancel_r, hover(LHit::Button(0)));
    ok.paint(cv, text, ok_r, hover(LHit::Button(1)));
}

/// "Change recurring event": this one, this and following, all.
pub fn paint_scope(cv: &mut Canvas, text: &mut Text, win: (f32, f32), s: &ScopeAsk, hits: &mut Vec<(R, Hit)>, hover: &dyn Fn(LHit) -> f32) {
    let content = field::LABEL_H + field::LABEL_GAP + 36.0 + 20.0 + DIALOG_BUTTON_H;
    let m = Modal::place(win, false, content);
    let deleting = s.patch.is_none();
    let title = i18n::t(if deleting { "plugin.calendar.scope.deleteTitle" } else { "plugin.calendar.scope.title" });
    hits.push((m.card, Hit::L(LHit::Card)));
    hits.push((m.close, Hit::L(LHit::Close)));
    m.paint(cv, text, win, title, hover(LHit::Close));
    let b = m.body;
    field::label(cv, text, b.0, b.1, b.2, i18n::t("plugin.calendar.scope.label"));
    let seg_r = (b.0, b.1 + field::LABEL_H + field::LABEL_GAP, b.2, 36.0);
    let labels = [i18n::t("plugin.calendar.scope.this"), i18n::t("plugin.calendar.scope.following"), i18n::t("plugin.calendar.scope.all")];
    let rects = widgets::segmented(cv, text, seg_r, &labels, s.choice, |i| hover(LHit::Choice(i as u8)));
    for (i, r) in rects.into_iter().enumerate() {
        hits.push((r, Hit::L(LHit::Choice(i as u8))));
    }
    let ok = if deleting {
        Button::new(i18n::t("plugin.calendar.detail.delete"), ButtonKind::Primary).icon(icons::trash).size(13.5)
    } else {
        Button::new(i18n::t("plugin.calendar.dialog.save"), ButtonKind::Primary).icon(icons::check).size(13.5)
    };
    let (ok_r, cancel_r) = dialog_buttons(text, b, seg_r.1 + 36.0 + 20.0, &ok);
    paint_dialog_buttons(cv, text, &ok, ok_r, cancel_r, hits, hover);
}

/// "Import events": the calendar they go to.
pub fn paint_pick(cv: &mut Canvas, text: &mut Text, win: (f32, f32), p: &PickCal, cals: &[store::Calendar], hits: &mut Vec<(R, Hit)>, hover: &dyn Fn(LHit) -> f32) {
    let content = field::LABEL_H + field::LABEL_GAP + 36.0 + 20.0 + DIALOG_BUTTON_H;
    let m = Modal::place(win, false, content);
    hits.push((m.card, Hit::L(LHit::Card)));
    hits.push((m.close, Hit::L(LHit::Close)));
    m.paint(cv, text, win, i18n::t("plugin.calendar.import.title"), hover(LHit::Close));
    let b = m.body;
    field::label(cv, text, b.0, b.1, b.2, i18n::t("plugin.calendar.dialog.calendarField"));
    let sel = (b.0, b.1 + field::LABEL_H + field::LABEL_GAP, b.2, 36.0);
    hits.push((sel, Hit::L(LHit::Select(0))));
    let name = p.ids.get(p.choice).and_then(|id| cals.iter().find(|c| &c.id == id)).map(model::calendar_name).unwrap_or_default();
    Select::new(name).paint(cv, text, sel, hover(LHit::Select(0)));
    let ok = Button::new(i18n::t("plugin.calendar.import.action"), ButtonKind::Primary).icon(icons::upload).size(13.5);
    let (ok_r, cancel_r) = dialog_buttons(text, b, sel.1 + 36.0 + 20.0, &ok);
    paint_dialog_buttons(cv, text, &ok, ok_r, cancel_r, hits, hover);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_columns_cover_the_width() {
        let mut g = GridLay { gutter: 52.0, col_w: 100.0, ..Default::default() };
        g.days = (0..7).map(|i| model::add_days(NaiveDate::from_ymd_opt(2026, 12, 20).unwrap(), i)).collect();
        assert_eq!(g.col_at(10.0), 0);
        assert_eq!(g.col_at(52.0 + 250.0), 2);
        assert_eq!(g.col_at(5000.0), 6);
        assert_eq!(g.col_x(3), 352.0);
    }

    #[test]
    fn segment_rect_follows_the_hours() {
        let g = GridLay { gutter: 40.0, col_w: 120.0, head_h: 32.0, strip_h: 26.0, days: vec![NaiveDate::from_ymd_opt(2026, 12, 20).unwrap()], ..Default::default() };
        let s = Segment { item: 0, day: 0, start: 600, end: 660, col: 1, cols: 2 };
        let r = seg_rect(&g, &s, 0.0);
        assert_eq!(r.1, HEADER + 58.0 + 10.0 * HOUR);
        assert_eq!(r.3, HOUR - 2.0);
        assert_eq!(r.0, 40.0 + 60.0 + 1.0);
    }
}
