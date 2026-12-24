//! The pages: the month with the coming days beside it, the week and day time grid, the
//! agenda, what a search found; dragging events; the small dialogs (scope of a change to
//! a recurring event, the calendar an import goes to).
//!
//! Everything is laid out once per data or size change (texts measured, cut
//! and placed in `layout_*`) and painted from those layouts.

use chrono::{Datelike, Local, NaiveDate, Timelike};

use lite_ui::access::{self, Info};
use lite_ui::app::Cx;
use lite_ui::button::{Button, ButtonKind, IconButton, PILL_H};
use lite_ui::canvas::{clipped, fill_circle, fill_rect, fill_rrect, shadow};
use lite_ui::color::{fade, mix};
use lite_ui::feedback::Empty;
use lite_ui::field;
use lite_ui::head;
use lite_ui::media;
use lite_ui::menu::Select;
use lite_ui::overlay::Modal;
use lite_ui::parts;
use lite_ui::text::baseline;
use lite_ui::tint;
use lite_ui::{i18n, inside, theme, widgets, Canvas, Text, Weight, R};

use crate::model::{self, Bar, Item, Segment};
use crate::{icons, Cal, Drag, Hit, LHit, PickCal, ScopeAsk, View, DRAG_THRESHOLD, PAD, TITLE_TOP};
use lite_calendar_core::store;

/// Under the title of a page.
const TITLE_GAP: f32 = 18.0;
/// The names over the month and the space between its days.
const NAMES_H: f32 = 25.4;
const DAY_GAP: f32 = 4.0;
/// A day is this much wider than tall.
const DAY_SHAPE: f32 = 1.25;
const DAY_R: f32 = 12.0;
const MONTH_FOOT: f32 = 24.0;
/// The month's share of the window beside the coming days.
const MONTH_SHARE: f32 = 1.25 / 2.25;
const SIDE_PAD: f32 = 16.0;
/// How far a page's tone goes down where it has no picture.
const TONE_H: f32 = 340.0;

/// A day's heading, the space under it and over the next one, and between two events.
const HEADING_H: f32 = 27.55;
const HEADING_GAP: f32 = 12.0;
const NEXT_GAP: f32 = 18.0;
const EVENT_GAP: f32 = 8.0;
const NOTE_H: f32 = 20.3;
const TOOL: f32 = 32.0;

pub const HOUR: f32 = 44.0;
const LANE_H: f32 = 22.0;
const STRIP_MAX: f32 = 100.0;
/// Narrow columns under this width.
const SMALL_GRID: f32 = 560.0;

/// A day of the month.
#[derive(Default)]
pub struct Cell {
    pub date: NaiveDate,
    pub r: R,
    pub other: bool,
    pub num: String,
    /// Something is on that day.
    pub busy: bool,
}

#[derive(Default)]
pub struct MonthLay {
    names: Vec<String>,
    pub cells: Vec<Cell>,
    names_y: f32,
    content_h: f32,
}

/// An event in a list.
pub struct Row {
    pub item: usize,
    /// Top in the list's content.
    pub y: f32,
    small: String,
    tools: bool,
}

/// The coming days, the agenda or what was found: events under their days.
#[derive(Default)]
pub struct ListLay {
    pub rows: Vec<Row>,
    heads: Vec<(f32, String)>,
    /// "No events" under a day that has none.
    note_y: Option<f32>,
    empty: Empty,
    /// Where the empty state goes, in the content.
    empty_y: Option<f32>,
    /// The agenda's "Show more days" button, in the content.
    more_y: Option<f32>,
    pub h: f32,
}

#[derive(Default)]
pub struct GridLay {
    /// Where the day heads start.
    top: f32,
    pub days: Vec<NaiveDate>,
    gutter: f32,
    /// The right edge of the days.
    pad: f32,
    col_w: f32,
    head_h: f32,
    strip_h: f32,
    wd: Vec<String>,
    nums: Vec<String>,
    hours: Vec<String>,
    bars: Vec<Bar>,
    segs: Vec<Segment>,
    seg_small: Vec<String>,
}

impl GridLay {
    fn hours_top(&self) -> f32 {
        self.top + self.head_h + self.strip_h
    }

    fn col_x(&self, i: usize) -> f32 {
        self.gutter + i as f32 * self.col_w
    }

    fn col_at(&self, x: f32) -> usize {
        (((x - self.gutter) / self.col_w.max(1.0)).floor().max(0.0) as usize).min(self.days.len().saturating_sub(1))
    }
}

/// Width of the month's page in a window `w` wide with the coming days beside it.
pub fn month_w(w: f32) -> f32 {
    (w * MONTH_SHARE).round()
}

// ---------- Month ----------

pub fn layout_month(c: &mut Cal) {
    let w = c.main_w();
    let d = c.selected;
    let grid = model::month_grid(d.year(), d.month(), c.ws);
    let m = &mut c.month;
    m.names = model::weekday_order(c.ws).iter().map(|&i| model::mid_sentence(model::weekday_name(i))).collect();
    m.names_y = c.title.h + TITLE_TOP + TITLE_GAP;
    let col = (w - 2.0 * PAD - 6.0 * DAY_GAP) / 7.0;
    let row = col / DAY_SHAPE;
    let top = m.names_y + theme::line(NAMES_H) + DAY_GAP;
    m.cells.clear();
    let mut on_day = std::mem::take(&mut c.scratch);
    for (i, date) in grid.into_iter().enumerate() {
        model::items_on(&c.items, date, &mut on_day);
        let (x, y) = (PAD + (i % 7) as f32 * (col + DAY_GAP), top + (i / 7) as f32 * (row + DAY_GAP));
        let r = (x.round(), y.round(), (x + col).round() - x.round(), (y + row).round() - y.round());
        m.cells.push(Cell { date, r, other: date.month() != d.month(), num: date.day().to_string(), busy: !on_day.is_empty() });
    }
    c.scratch = on_day;
    let weeks = (m.cells.len() / 7) as f32;
    m.content_h = top + weeks * (row + DAY_GAP) - DAY_GAP + MONTH_FOOT;
    c.scroll.layout(m.content_h, c.h);
    // The coming days, from the chosen one.
    let to = model::add_days(d, crate::SIDE_DAYS);
    let mut groups = model::agenda_days(&c.items, d, to);
    if !groups.is_empty() && groups[0].0 != d {
        groups.insert(0, (d, Vec::new()));
    }
    let lw = c.side_list().2;
    layout_list(&mut c.detail, &c.text, &c.items, &c.calendars, groups, c.today, lw);
    c.detail_scroll.layout(c.detail.h, c.side_list().3);
}

/// Lays events out under their days; [`ListLay::h`] is the height.
fn layout_list(l: &mut ListLay, text: &Text, items: &[Item], cals: &[store::Calendar], groups: Vec<(NaiveDate, Vec<usize>)>, today: NaiveDate, w: f32) {
    l.rows.clear();
    l.heads.clear();
    (l.empty_y, l.more_y, l.note_y) = (None, None, None);
    let mut y = 0.0;
    for (n, (day, list)) in groups.iter().enumerate() {
        if n > 0 {
            y += NEXT_GAP;
        }
        l.heads.push((y, model::day_heading(*day, today)));
        y += theme::line(HEADING_H) + HEADING_GAP;
        if list.is_empty() {
            l.note_y = Some(y - 4.0);
            y += theme::line(NOTE_H) - 4.0;
        }
        for (k, &i) in list.iter().enumerate() {
            if k > 0 {
                y += EVENT_GAP;
            }
            l.rows.push(row_for(&items[i], i, *day, y, cals));
            y += theme::line(parts::EVENT_H);
        }
    }
    if groups.is_empty() {
        l.empty_y = Some(y + 24.0);
        y += 24.0 + l.empty.layout(text, i18n::t("plugin.calendar.empty.noEventsBody"), w);
    }
    l.h = y + SIDE_PAD;
}

fn row_for(it: &Item, i: usize, day: NaiveDate, y: f32, cals: &[store::Calendar]) -> Row {
    // Only when it starts: the event says the rest.
    let mut small = model::fmt_time(it, day);
    if let Some(i) = small.find('–') {
        small.truncate(i);
    }
    let about = it.description.lines().next().unwrap_or("").trim();
    let rule = if it.recurring { model::recurrence_text(&it.rrule) } else { String::new() };
    for part in [it.location.trim(), about, rule.as_str()] {
        if !part.is_empty() {
            small.push_str(" · ");
            small.push_str(part);
        }
    }
    let read_only = cals.iter().find(|c| c.id == it.calendar_id).is_some_and(|c| c.read_only);
    Row { item: i, y, small, tools: !read_only }
}

/// Previous and next beside a page's title, `dy` from their place.
pub fn paint_title(c: &mut Cal, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>, dy: f32) {
    c.title.paint(cv, &mut c.text, dy);
    for (r, (hit, icon, name)) in c.title.buttons(dy).zip([(Hit::Prev, "ui/chevron-left", "plugin.calendar.toolbar.previous"), (Hit::Next, "ui/chevron-right", "plugin.calendar.toolbar.next")]) {
        hits.push((r, hit));
        access::add(cv, r, || Info::button(i18n::t(name)));
        let _q = access::quiet(cv);
        IconButton::new(icon).soft().paint(cv, r, c.fx.get(hit));
    }
}

/// The page's tone, going over to the page under its title.
fn ground(c: &Cal, cv: &mut Canvas, w: f32, h: f32, dy: f32) {
    if dy + h > 0.0 && cv.visible(0.0, dy, w, h) {
        head::tone_down(cv, (0.0, dy, w, h.min(c.h - dy)));
    }
}

pub fn paint_month(c: &mut Cal, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    let w = c.main_w();
    c.scroll.pane(cv, (0.0, 0.0, w, c.h));
    let dy = -c.scroll.offset().round();
    ground(c, cv, w, c.month.content_h, dy);
    paint_title(c, cv, hits, dy);
    let th = theme::current();
    let (ink, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
    let (key, on_key) = (th.color("palette.key"), th.color("palette.on_key"));
    let m = &c.month;
    for (name, cell) in m.names.iter().zip(&m.cells) {
        let at = baseline(m.names_y + dy, theme::line(NAMES_H), 12.0);
        let name = c.text.fit(name, 12.0, Weight::Regular, cell.r.2);
        c.text.draw_center(cv, &name, cell.r.0 + cell.r.2 / 2.0, at, 12.0, Weight::Regular, muted);
    }
    let drop = c.drag.as_ref().filter(|d| d.active).and_then(|d| d.over);
    let radius = th.round(DAY_R);
    for (i, cell) in m.cells.iter().enumerate() {
        let r = (cell.r.0, cell.r.1 + dy, cell.r.2, cell.r.3);
        if r.1 + r.3 < 0.0 || r.1 > c.h {
            continue;
        }
        let hit = Hit::Cell(i as u16);
        hits.push((r, hit));
        if !cv.visible(r.0, r.1, r.2, r.3) {
            continue;
        }
        let today = cell.date == c.today;
        access::add(cv, r, || Info::button(&model::day_label(cell.date, false)).on(cell.date == c.selected));
        if today {
            fill_rrect(cv, r.0, r.1, r.2, r.3, radius, key);
        } else if cell.date == c.selected {
            fill_rrect(cv, r.0, r.1, r.2, r.3, radius, th.color("palette.soft2"));
        } else {
            let hv = c.fx.get(hit);
            if hv > 0.0 {
                fill_rrect(cv, r.0, r.1, r.2, r.3, radius, fade(th.color("palette.soft"), hv));
            }
        }
        if drop == Some(i) {
            fill_rrect(cv, r.0, r.1, r.2, r.3, radius, fade(accent, 0.3));
        }
        let dim = if cell.other { 0.35 } else { 1.0 };
        let (col, weight) = if today { (on_key, Weight::Bold) } else { (fade(ink, dim), Weight::Regular) };
        c.text.draw_center(cv, &cell.num, r.0 + r.2 / 2.0, baseline(r.1, r.3, 14.0), 14.0, weight, col);
        // Today is filled, and what it has stands first in the column beside.
        if cell.busy && !today {
            fill_circle(cv, r.0 + r.2 / 2.0, r.1 + r.3 - 9.5, 2.5, fade(accent, dim));
        }
    }
}

/// Where the coming days scroll.
pub fn side_view(c: &Cal) -> R {
    let a = c.side_list();
    (a.0 - SIDE_PAD, lite_ui::top::H, a.2 + 2.0 * SIDE_PAD, c.h - lite_ui::top::H)
}

/// The coming days: beside the month, or (narrow) a page of their own over it.
pub fn paint_side(c: &mut Cal, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    if c.panes.is_stacked() {
        head::still_tone(cv, (0.0, 0.0, c.w, TONE_H.min(c.h)));
    } else {
        let x = c.main_w();
        parts::side_ground(cv, (x, 0.0, c.w - x, c.h));
    }
    let area = c.side_list();
    let top = area.1 - c.detail_scroll.offset().round();
    let view = (area.0, lite_ui::top::H, area.2, c.h - lite_ui::top::H);
    c.detail_scroll.pane(cv, side_view(c));
    list_hits(c, hits, List::Side, top, view);
    if c.detail_scroll.scrolls() {
        clipped(cv, side_view(c), |cv| paint_list(c, cv, List::Side, area, top));
        c.detail_scroll.paint_bar(cv, (area.0, view.1, area.2 + SIDE_PAD, view.3));
    } else {
        paint_list(c, cv, List::Side, area, top);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum List {
    Side,
    Page,
}

impl List {
    fn of(self, c: &Cal) -> &ListLay {
        if self == List::Side { &c.detail } else { &c.agenda }
    }
}

/// An event's place on the screen and that of its Delete button.
fn row_rects(row: &Row, area: R, top: f32) -> (R, R) {
    let r = (area.0, top + row.y, area.2, theme::line(parts::EVENT_H));
    (r, (r.0 + r.2 - 12.0 - TOOL, r.1 + (r.3 - TOOL) / 2.0, TOOL, TOOL))
}

/// Where a list can be pressed, inside `view`.
fn list_hits(c: &Cal, hits: &mut Vec<(R, Hit)>, which: List, top: f32, view: R) {
    let area = if which == List::Side { c.side_list() } else { c.page_list() };
    let l = which.of(c);
    let mut push = |r: R, h: Hit| {
        let (y0, y1) = (r.1.max(view.1), (r.1 + r.3).min(view.1 + view.3));
        if y1 > y0 {
            hits.push(((r.0, y0, r.2, y1 - y0), h));
        }
    };
    for (n, row) in l.rows.iter().enumerate() {
        let (r, del) = row_rects(row, area, top);
        push(r, Hit::Row(n as u16));
        if row.tools {
            push(del, Hit::RowDelete(n as u16));
        }
    }
    if let Some(my) = l.more_y {
        push(more_rect(area, top + my), Hit::AgendaMore);
    }
}

fn more_rect(area: R, y: f32) -> R {
    (area.0 + area.2 / 2.0 - 21.0, y, 42.0, 42.0)
}

/// Paints a list whose content starts at `top`, in the columns of `area`.
fn paint_list(c: &mut Cal, cv: &mut Canvas, which: List, area: R, top: f32) {
    let muted = theme::current().color("palette.muted");
    let danger = theme::current().color("palette.danger");
    let l = if which == List::Side { &c.detail } else { &c.agenda };
    for (y, label) in &l.heads {
        let h = theme::line(HEADING_H);
        if cv.visible(area.0, top + y, area.2, h) {
            media::heading(cv, &mut c.text, area.0, baseline(top + y, h, media::HEADING), label, area.2);
        }
    }
    if let Some(y) = l.note_y {
        c.text.draw_fit(cv, i18n::t("plugin.calendar.empty.noEvents"), area.0, baseline(top + y, theme::line(NOTE_H), 14.0), 14.0, Weight::Regular, muted, area.2);
    }
    for (n, row) in l.rows.iter().enumerate() {
        let (r, del) = row_rects(row, area, top);
        if !cv.visible(r.0, r.1, r.2, r.3) {
            continue;
        }
        let it = &c.items[row.item];
        let n = n as u16;
        let over = c.fx.get(Hit::RowDelete(n));
        let hv = c.fx.get(Hit::Row(n)).max(over);
        // The button shows with the pointer on the event.
        parts::event(cv, &mut c.text, r, it.color, &it.title, &row.small, hv);
        // One that repeats says so where that button comes.
        if it.recurring {
            let away = if row.tools { 1.0 - hv } else { 1.0 };
            icons::repeat(cv, del.0 + del.2 / 2.0, del.1 + del.3 / 2.0, 14.0, fade(muted, away));
        }
        if row.tools && hv > 0.0 {
            let ink = fade(mix(muted, danger, over), hv);
            access::add(cv, del, || Info::button(i18n::t("plugin.calendar.detail.delete")));
            let _q = access::quiet(cv);
            fill_circle(cv, del.0 + TOOL / 2.0, del.1 + TOOL / 2.0, TOOL / 2.0, fade(theme::current().color("palette.tone"), hv));
            IconButton::new("ui/trash").size(18.0).color(ink).paint(cv, del, over);
        }
    }
    if let Some(ey) = l.empty_y {
        let title = if which == List::Page && !c.finding() { "plugin.calendar.empty.noUpcoming" } else { "plugin.calendar.empty.noEvents" };
        l.empty.paint(cv, &mut c.text, (area.0, top + ey, area.2, 220.0), icons::calendar, i18n::t(title), i18n::t("plugin.calendar.empty.noEventsBody"));
    }
    if let Some(my) = l.more_y {
        let r = more_rect(area, top + my);
        access::add(cv, r, || Info::button(i18n::t("plugin.calendar.agenda.more")));
        let _q = access::quiet(cv);
        IconButton::new("ui/chevron-down").soft().paint(cv, r, c.fx.get(Hit::AgendaMore));
    }
}

// ---------- Agenda and search ----------

pub fn layout_agenda(c: &mut Cal) {
    let groups = if c.finding() {
        let mut days: Vec<(NaiveDate, Vec<usize>)> = Vec::new();
        for (i, it) in c.items.iter().enumerate() {
            match days.last_mut().filter(|d| d.0 == it.date) {
                Some(d) => d.1.push(i),
                None => days.push((it.date, vec![i])),
            }
        }
        days
    } else {
        model::agenda_days(&c.items, c.selected, model::add_days(c.selected, c.agenda_days - 1))
    };
    let w = c.page_list().2;
    let finding = c.finding();
    layout_list(&mut c.agenda, &c.text, &c.items, &c.calendars, groups, c.today, w);
    let l = &mut c.agenda;
    if !finding {
        l.more_y = Some(l.h + 4.0);
        l.h += 4.0 + 42.0;
    }
    let h = c.page_list().1 + c.agenda.h + MONTH_FOOT;
    c.scroll.layout(h, c.h);
}

pub fn paint_agenda(c: &mut Cal, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    c.scroll.pane(cv, (0.0, 0.0, c.w, c.h));
    let dy = -c.scroll.offset().round();
    ground(c, cv, c.w, TONE_H, dy);
    paint_title(c, cv, hits, dy);
    let area = c.page_list();
    list_hits(c, hits, List::Page, area.1 + dy, (0.0, 0.0, c.w, c.h));
    paint_list(c, cv, List::Page, area, area.1 + dy);
    c.scroll.paint_bar(cv, (0.0, lite_ui::top::H, c.w, c.h - lite_ui::top::H));
}

// ---------- Week and day ----------

pub fn layout_grid(c: &mut Cal) {
    let w = c.w;
    let (from, n) = if c.view == View::Day { (c.selected, 1) } else { c.week_span() };
    let small = w <= SMALL_GRID;
    let all_day = i18n::t("plugin.calendar.event.allDay");
    let g = &mut c.grid;
    g.top = c.title.h + TITLE_TOP + if small { 10.0 } else { TITLE_GAP };
    g.days = (0..n).map(|i| model::add_days(from, i)).collect();
    // The hours, and "All day" over them in as much room as it needs, within reason.
    g.gutter = if small { 52.0 } else { (PAD + c.text.width(all_day, 12.0, Weight::Regular) + 12.0).clamp(76.0, 130.0) }.round();
    g.pad = if small { 8.0 } else { PAD - 12.0 };
    g.col_w = ((w - g.gutter - g.pad) / n as f32).max(1.0);
    // One day's name is in the title already.
    g.head_h = if n == 1 { 0.0 } else { theme::line(17.4) + 34.0 };
    g.wd = g.days.iter().map(|d| model::mid_sentence(model::weekday_name(model::weekday0(*d)))).collect();
    g.nums = g.days.iter().map(|d| d.day().to_string()).collect();
    if g.hours.is_empty() {
        g.hours = (1..24).map(|h| format!("{h:02}:00")).collect();
    }
    g.bars = model::strip_bars(&c.items, &g.days);
    let lanes = g.bars.iter().map(|b| b.lane + 1).max().unwrap_or(1);
    g.strip_h = (8.0 + lanes as f32 * (LANE_H + 3.0)).clamp(33.0, STRIP_MAX);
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
    g.seg_small = segs
        .iter()
        .map(|s| {
            let it = &c.items[s.item];
            let time = model::fmt_time(it, g.days[s.day]);
            if it.location.is_empty() { time } else { format!("{time} · {}", it.location) }
        })
        .collect();
    g.segs = segs;
    let view = c.h - g.hours_top();
    c.grid_scroll.layout(24.0 * HOUR + 12.0, view.max(0.0));
    if !c.grid_scrolled {
        c.grid_scrolled = true;
        c.grid_scroll.jump(7.0 * HOUR - 8.0);
    }
}

/// The hours of the time grid, where they scroll.
pub fn hours_area(c: &Cal) -> R {
    let top = c.grid.hours_top();
    (0.0, top, c.w, (c.h - top).max(0.0))
}

/// The rectangle of a time grid segment on the screen.
fn seg_rect(g: &GridLay, s: &Segment, off: f32) -> R {
    let top = g.hours_top() - off;
    let x = g.col_x(s.day);
    let cw = (g.col_w - 4.0) / s.cols as f32;
    let y = top + s.start as f32 / 60.0 * HOUR;
    let h = ((s.end - s.start) as f32 / 60.0 * HOUR - 2.0).max(18.0);
    (x + 2.0 + s.col as f32 * cw, y, cw - 2.0, h)
}

pub fn paint_grid(c: &mut Cal, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    head::still_tone(cv, (0.0, 0.0, c.w, TONE_H.min(c.h)));
    paint_title(c, cv, hits, 0.0);
    let area = hours_area(c);
    c.grid_scroll.pane(cv, area);
    let off = c.grid_scroll.offset().round();
    let foot = area.1 + area.3;
    // Where it can be pressed: the hours, then the events over them.
    let g = &c.grid;
    for i in 0..g.days.len() {
        hits.push(((g.col_x(i), area.1, g.col_w, area.3), Hit::Col(i as u8)));
    }
    for (k, s) in g.segs.iter().enumerate() {
        let r = seg_rect(g, s, off);
        let cut = |r: R| {
            let (y0, y1) = (r.1.max(area.1), (r.1 + r.3).min(foot));
            (y1 > y0).then_some((r.0, y0, r.2, y1 - y0))
        };
        let Some(seen) = cut(r) else { continue };
        hits.push((seen, Hit::Seg(k as u16)));
        let it = &c.items[s.item];
        if g.days[s.day] == it.end_date && !it.read_only {
            hits.extend(cut((r.0, r.1 + r.3 - 7.0, r.2, 7.0)).map(|r| (r, Hit::SegEdge(k as u16))));
        }
    }
    clipped(cv, area, |cv| paint_hours(c, cv, off));
    c.grid_scroll.paint_bar(cv, area);
    paint_days(c, cv, hits);
}

/// The hours that scroll: their lines, the events, the time now.
fn paint_hours(c: &mut Cal, cv: &mut Canvas, off: f32) {
    let th = theme::current();
    let muted = th.color("palette.muted");
    let line = th.color("palette.soft");
    let g = &c.grid;
    let top = g.hours_top() - off;
    let right = g.col_x(g.days.len());
    if let Some(i) = g.days.iter().position(|d| *d == c.today).filter(|_| g.days.len() > 1) {
        fill_rrect(cv, g.col_x(i), top, g.col_w, 24.0 * HOUR, th.round(DAY_R), th.color("palette.soft"));
    }
    for h in 1..24 {
        let y = (top + h as f32 * HOUR).round();
        if !cv.visible(0.0, y - 8.0, c.w, 16.0) {
            continue;
        }
        fill_rect(cv, g.gutter, y, right - g.gutter, 1.0, line);
        c.text.draw_right(cv, &g.hours[h - 1], g.gutter - 10.0, y + 4.0, 12.0, Weight::Regular, muted);
    }
    let dragged = c.drag.as_ref().filter(|d| d.active).map(|d| d.item);
    for (k, s) in g.segs.iter().enumerate() {
        let r = seg_rect(g, s, off);
        if !cv.visible(r.0, r.1, r.2, r.3) {
            continue;
        }
        let it = &c.items[s.item];
        let hv = c.fx.get(Hit::Seg(k as u16)).max(c.fx.get(Hit::SegEdge(k as u16)));
        if dragged == Some(s.item) {
            fill_rrect(cv, r.0, r.1, r.2, r.3, th.round(9.0), fade(it.color, 0.12));
            continue;
        }
        parts::event_block(cv, &mut c.text, r, it.color, &it.title, &g.seg_small[k], hv);
        if g.days[s.day] == it.end_date && !it.read_only && hv > 0.0 {
            fill_rrect(cv, r.0 + r.2 / 2.0 - 9.0, r.1 + r.3 - 4.0, 18.0, 2.0, 1.0, fade(tint::wash(it.color).1, hv));
        }
    }
    // The current time.
    if let Some(i) = g.days.iter().position(|d| *d == c.today) {
        let now = Local::now();
        let y = top + (now.hour() * 60 + now.minute()) as f32 / 60.0 * HOUR;
        let red = th.color("palette.danger");
        let x = g.col_x(i);
        fill_rect(cv, x, y - 1.0, g.col_w, 2.0, red);
        fill_circle(cv, x, y, 4.0, red);
    }
}

/// What stands over the hours: the days, and the events of whole days.
fn paint_days(c: &mut Cal, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    let th = theme::current();
    let (ink, muted) = (th.color("palette.text"), th.color("palette.muted"));
    let g = &c.grid;
    let sy = g.top + g.head_h;
    hits.push(((g.gutter, sy, g.col_w * g.days.len() as f32, g.strip_h), Hit::Strip));
    if cv.visible(0.0, sy, c.w, g.strip_h) {
        let label = i18n::t("plugin.calendar.event.allDay");
        let shown = c.text.fit(label, 12.0, Weight::Regular, g.gutter - 14.0);
        c.text.draw_right(cv, &shown, g.gutter - 10.0, baseline(sy + 4.0, LANE_H, 12.0), 12.0, Weight::Regular, muted);
        fill_rect(cv, g.gutter, sy + g.strip_h - 1.0, g.col_w * g.days.len() as f32, 1.0, th.color("palette.soft2"));
    }
    for (k, b) in g.bars.iter().enumerate() {
        let y = sy + 4.0 + b.lane as f32 * (LANE_H + 3.0);
        if y + LANE_H > sy + g.strip_h {
            continue;
        }
        let x0 = g.col_x(b.first) + 2.0;
        let r = (x0, y, g.col_x(b.last + 1) - 2.0 - x0, LANE_H);
        hits.push((r, Hit::Bar(k as u16)));
        let it = &c.items[b.item];
        parts::event_block(cv, &mut c.text, r, it.color, &it.title, "", c.fx.get(Hit::Bar(k as u16)));
    }
    if g.head_h < 1.0 {
        return;
    }
    let name_h = theme::line(17.4);
    for (i, day) in g.days.iter().enumerate() {
        let r = (g.col_x(i) + 2.0, g.top, g.col_w - 4.0, g.head_h - 4.0);
        let hit = Hit::DayHead(i as u8);
        hits.push((r, hit));
        if !cv.visible(r.0, r.1, r.2, r.3) {
            continue;
        }
        access::add(cv, r, || Info::button(&model::day_label(*day, false)).on(*day == c.selected));
        let cx = r.0 + r.2 / 2.0;
        let name = c.text.fit(&g.wd[i], 12.0, Weight::Regular, r.2);
        c.text.draw_center(cv, &name, cx, baseline(r.1, name_h, 12.0), 12.0, Weight::Regular, muted);
        // The number stands as in the month: today on the key's color.
        let nw = 44.0_f32.min(r.2);
        let n = (cx - nw / 2.0, r.1 + name_h, nw, 30.0);
        let radius = th.round(10.0);
        let today = *day == c.today;
        if today {
            fill_rrect(cv, n.0, n.1, n.2, n.3, radius, th.color("palette.key"));
        } else if *day == c.selected {
            fill_rrect(cv, n.0, n.1, n.2, n.3, radius, th.color("palette.soft2"));
        } else {
            widgets::highlight(cv, n, radius, 0.07, c.fx.get(hit));
        }
        let (col, weight) = if today { (th.color("palette.on_key"), Weight::Bold) } else { (ink, Weight::Regular) };
        c.text.draw_center(cv, &g.nums[i], cx, baseline(n.1, n.3, 14.0), 14.0, weight, col);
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
        Hit::Row(i) => {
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
    let l = if c.lists() { &c.agenda } else { &c.detail };
    l.rows.get(i as usize).map(|r| c.items[r.item].clone())
}

/// The minute of the day at screen y on the time grid.
fn minutes_at(c: &Cal, y: f32) -> f32 {
    (y - c.grid.hours_top() + c.grid_scroll.offset()) / HOUR * 60.0
}

// ---------- Dragging ----------

pub fn start_drag(c: &mut Cal, h: Hit, x: f32, y: f32) {
    let (item, from, grab) = match h {
        // From the coming days to a day of the month.
        Hit::Row(k) => {
            let Some(row) = c.detail.rows.get(k as usize) else { return };
            (row.item, c.items[row.item].date, 0.0)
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
        inside((cell.r.0, cell.r.1 - off, cell.r.2, cell.r.3), x, y)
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
        Hit::Row(_) => {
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
            Hit::Row(_) => press(c, cx, d.hit, x, y),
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

/// What a drag shows: a small event by the pointer (month) or the event at its
/// new place (time grid).
pub fn paint_drag(c: &mut Cal, cv: &mut Canvas) {
    let Some(d) = c.drag.as_mut().filter(|d| d.active) else { return };
    let it = &c.items[d.item];
    let tone = theme::current().color("palette.tone");
    let mut lifted = |cv: &mut Canvas, r: R, small: &str| {
        let radius = theme::current().round(9.0).min(r.3 / 2.0);
        shadow(cv, r.0, r.1, r.2, r.3, radius, 4, 0.2, 4.0);
        fill_rrect(cv, r.0, r.1, r.2, r.3, radius, tone);
        parts::event_block(cv, &mut c.text, r, it.color, &it.title, small, 0.0);
    };
    match d.hit {
        Hit::Row(_) => lifted(cv, (d.pointer.0 + 8.0, d.pointer.1 + 8.0, 200.0, 28.0), ""),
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
            // The hours end where the days begin.
            let top = g.hours_top();
            let area = (0.0, top, c.w, (c.h - top).max(0.0));
            clipped(cv, area, |cv| lifted(cv, r, &d.label));
        }
        _ => {}
    }
}

// ---------- Small dialogs ----------

const DIALOG_BUTTON_H: f32 = PILL_H;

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
    let content = field::LABEL_H + field::LABEL_GAP + 40.0 + 20.0 + DIALOG_BUTTON_H;
    let m = Modal::place(win, false, content);
    let deleting = s.patch.is_none();
    let title = i18n::t(if deleting { "plugin.calendar.scope.deleteTitle" } else { "plugin.calendar.scope.title" });
    hits.push((m.card, Hit::L(LHit::Card)));
    hits.push((m.close, Hit::L(LHit::Close)));
    m.paint(cv, text, win, title, hover(LHit::Close));
    let b = m.body;
    field::label(cv, text, b.0, b.1, b.2, i18n::t("plugin.calendar.scope.label"));
    let seg_r = (b.0, b.1 + field::LABEL_H + field::LABEL_GAP, b.2, 40.0);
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
    let (ok_r, cancel_r) = dialog_buttons(text, b, seg_r.1 + 40.0 + 20.0, &ok);
    paint_dialog_buttons(cv, text, &ok, ok_r, cancel_r, hits, hover);
}

/// "Import events": the calendar they go to.
pub fn paint_pick(cv: &mut Canvas, text: &mut Text, win: (f32, f32), p: &PickCal, cals: &[store::Calendar], hits: &mut Vec<(R, Hit)>, hover: &dyn Fn(LHit) -> f32) {
    let content = field::LABEL_H + field::LABEL_GAP + 40.0 + 20.0 + DIALOG_BUTTON_H;
    let m = Modal::place(win, false, content);
    hits.push((m.card, Hit::L(LHit::Card)));
    hits.push((m.close, Hit::L(LHit::Close)));
    m.paint(cv, text, win, i18n::t("plugin.calendar.import.title"), hover(LHit::Close));
    let b = m.body;
    field::label(cv, text, b.0, b.1, b.2, i18n::t("plugin.calendar.dialog.calendarField"));
    let sel = (b.0, b.1 + field::LABEL_H + field::LABEL_GAP, b.2, 40.0);
    hits.push((sel, Hit::L(LHit::Select(0))));
    let name = p.ids.get(p.choice).and_then(|id| cals.iter().find(|c| &c.id == id)).map(model::calendar_name).unwrap_or_default();
    Select::new(name).paint(cv, text, sel, hover(LHit::Select(0)));
    let ok = Button::new(i18n::t("plugin.calendar.import.action"), ButtonKind::Primary).icon(icons::upload).size(13.5);
    let (ok_r, cancel_r) = dialog_buttons(text, b, sel.1 + 40.0 + 20.0, &ok);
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
        let g = GridLay { top: 130.0, gutter: 40.0, col_w: 124.0, head_h: 32.0, strip_h: 26.0, days: vec![NaiveDate::from_ymd_opt(2026, 12, 20).unwrap()], ..Default::default() };
        let s = Segment { item: 0, day: 0, start: 600, end: 660, col: 1, cols: 2 };
        let r = seg_rect(&g, &s, 0.0);
        assert_eq!(r.1, 130.0 + 58.0 + 10.0 * HOUR);
        assert_eq!(r.3, HOUR - 2.0);
        assert_eq!(r.0, 40.0 + 60.0 + 2.0);
    }
}
