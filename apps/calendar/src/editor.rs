//! The event editor (LiteAura's `buildEditor`, `openNew`, `openEdit`,
//! `saveEditor`): a wide modal with the title, the calendar, all day, start and
//! end, the repeat rule (with its box: every N, weekdays, monthly mode, end),
//! the reminders, the location and the notes; Delete, Export, Cancel and Save
//! at the bottom. A read-only calendar's event shows without Save and Delete.

use chrono::{Datelike, NaiveDate};

use lite_calendar_core::store::{Calendar, Patch};
use lite_ui::app::Cx;
use lite_ui::button::{self, Button, ButtonKind};
use lite_ui::canvas::{clipped, fill_rect};
use lite_ui::data::{self, CHIP_H};
use lite_ui::field::{self, FieldEvent, TextField, ToggleRow};
use lite_ui::menu;
use lite_ui::overlay::Modal;
use lite_ui::scroll::Scroll;
use lite_ui::textarea::{TaEvent, TaStyle, TextArea};
use lite_ui::{i18n, keys, theme, Canvas, Key, Text, Weight, R};

use crate::model::{self, Ends, Form, Freq, Item};
use crate::{icons, Cal, ChooseFor, DateFor, Hit, LHit, MenuFor};

// Text fields.
const F_TITLE: u8 = 0;
const F_START: u8 = 1;
const F_END: u8 = 2;
const F_INTERVAL: u8 = 3;
const F_COUNT: u8 = 4;
const F_AMOUNT: u8 = 5;
const F_LOCATION: u8 = 6;
const F_NOTES: u8 = 7;
const FIELDS: [u8; 8] = [F_TITLE, F_START, F_END, F_INTERVAL, F_COUNT, F_AMOUNT, F_LOCATION, F_NOTES];
// Selects.
const S_CALENDAR: u8 = 0;
const S_REPEAT: u8 = 1;
const S_MONTH: u8 = 2;
const S_ENDS: u8 = 3;
const S_ADD: u8 = 4;
const S_UNIT: u8 = 5;
// Date buttons.
const D_START: u8 = 0;
const D_END: u8 = 1;
const D_UNTIL: u8 = 2;
// Buttons.
const B_CANCEL: u8 = 0;
const B_SAVE: u8 = 1;
const B_DELETE: u8 = 2;
const B_EXPORT: u8 = 3;
const B_ADD_CUSTOM: u8 = 4;

const CONTROL_H: f32 = 36.0;
const GAP: f32 = 16.0;
const BOX_GAP: f32 = 14.0;
const TEXT: f32 = 13.5;
const NUMBER_W: f32 = 84.0;
const ACTIONS_H: f32 = 34.0;

fn time_char(c: char) -> bool {
    c.is_ascii_digit() || c == ':'
}

fn digit(c: char) -> bool {
    c.is_ascii_digit()
}

/// A label over a control, in the content's coordinates.
struct Label {
    y: f32,
    x: f32,
    text: &'static str,
}

/// Where everything goes, in the content's coordinates (0 at the body's top).
#[derive(Default)]
struct Lay {
    labels: Vec<Label>,
    fields: Vec<(u8, R)>,
    selects: Vec<(u8, R)>,
    dates: Vec<(u8, R)>,
    toggle: R,
    weekday_chips: Vec<(usize, R)>,
    reminder_chips: Vec<R>,
    no_reminders: Option<(f32, f32)>,
    repeat_box: Option<(f32, f32)>,
    every: (f32, f32),
    unit: (f32, f32),
    add_custom: R,
    notes: R,
    buttons: Vec<(u8, R)>,
    h: f32,
}

pub struct Editor {
    /// The occurrence edited; `None` for a new event.
    item: Option<Box<Item>>,
    read_only: bool,
    title: String,
    cals: Vec<Calendar>,
    calendar: usize,
    all_day: bool,
    date: NaiveDate,
    end_date: NaiveDate,
    /// Days between the start and the end (kept when the start moves).
    span: i64,
    /// Minutes between the start and the end (kept when the start time moves).
    duration: i32,
    fields: Vec<TextField>,
    notes: TextArea,
    form: Form,
    /// Repeat menu holds "Custom" (the rule came from elsewhere).
    custom: bool,
    reminders: Vec<i64>,
    unit: usize,
    toggle: ToggleRow,
    ws: usize,
    focus: Option<u8>,
    modal: Modal,
    pub scroll: Scroll,
    lay: Lay,
    win: (f32, f32),
    flow: Vec<R>,
    /// Texts the paint shows, made again only when what they show changes:
    /// the interval's unit ("weeks"), the monthly modes and the calendar's name.
    unit_text: (i64, &'static str, String),
    month_text: (NaiveDate, [String; 2]),
    calendar_text: (usize, String),
    /// The start, end and until dates as shown, for the date and width they were made for.
    date_texts: [(Option<NaiveDate>, f32, String); 3],
}

impl Editor {
    fn base(text: &Text, cals: &[Calendar], date: NaiveDate, ws: usize) -> Editor {
        let mut fields: Vec<TextField> = FIELDS.iter().map(|_| TextField::new("")).collect();
        fields[F_TITLE as usize].max_len = 200;
        for f in [F_START, F_END] {
            fields[f as usize].max_len = 5;
            fields[f as usize].allow = Some(time_char);
        }
        for f in [F_INTERVAL, F_COUNT, F_AMOUNT] {
            fields[f as usize].max_len = 3;
            fields[f as usize].allow = Some(digit);
        }
        fields[F_LOCATION as usize].max_len = 500;
        let mut notes = TextArea::new(TaStyle::field(TEXT));
        notes.set_text("", text);
        let calendar = cals.iter().position(|c| c.is_default).unwrap_or(0);
        Editor {
            item: None,
            read_only: false,
            title: i18n::t("plugin.calendar.toolbar.newEvent").to_string(),
            cals: cals.to_vec(),
            calendar,
            all_day: false,
            date,
            end_date: date,
            span: 0,
            duration: 60,
            fields,
            notes,
            form: model::form_from_rule("", date),
            custom: false,
            reminders: Vec::new(),
            unit: 0,
            toggle: ToggleRow::new(i18n::t("plugin.calendar.event.allDay"), ""),
            ws,
            focus: None,
            modal: Modal::place((0.0, 0.0), true, 0.0),
            scroll: Scroll::default(),
            lay: Lay::default(),
            win: (0.0, 0.0),
            flow: Vec::new(),
            unit_text: (0, "", String::new()),
            month_text: (NaiveDate::MIN, [String::new(), String::new()]),
            calendar_text: (usize::MAX, String::new()),
            date_texts: [(None, 0.0, String::new()), (None, 0.0, String::new()), (None, 0.0, String::new())],
        }
    }

    fn date_of(&self, d: u8) -> Option<NaiveDate> {
        match d {
            D_START => Some(self.date),
            D_END => Some(self.end_date),
            _ => self.form.until,
        }
    }

    /// Makes the painted texts that are out of date.
    fn refresh_texts(&mut self, text: &Text) {
        let n: i64 = self.field(F_INTERVAL).text().parse().unwrap_or(1).max(1);
        let unit = self.form.freq.unit();
        if (self.unit_text.0, self.unit_text.1) != (n, unit) {
            let key = match unit {
                "week" => "plugin.calendar.repeat.unit.week",
                "month" => "plugin.calendar.repeat.unit.month",
                "year" => "plugin.calendar.repeat.unit.year",
                _ => "plugin.calendar.repeat.unit.day",
            };
            self.unit_text = (n, unit, i18n::tp(key, n, &[]));
        }
        if self.month_text.0 != self.date {
            self.month_text = (self.date, self.month_modes());
        }
        for i in 0..self.lay.dates.len() {
            let (d, r) = self.lay.dates[i];
            let date = self.date_of(d);
            let slot = &self.date_texts[d.min(2) as usize];
            if slot.0 == date && slot.1 == r.2 {
                continue;
            }
            // The weekday goes first when the whole date does not fit beside the icon.
            let label = match date {
                Some(day) => {
                    let long = model::day_label(day, true);
                    if text.width(&long, 13.5, Weight::Regular) <= r.2 - 46.0 {
                        long
                    } else {
                        format!("{} {} {}", day.day(), model::month_name(day.month()), day.year())
                    }
                }
                None => String::new(),
            };
            self.date_texts[d.min(2) as usize] = (date, r.2, label);
        }
        if self.calendar_text.0 != self.calendar {
            let name = self.cals.get(self.calendar).map(model::calendar_name).unwrap_or_default().to_string();
            self.calendar_text = (self.calendar, name);
        }
    }

    pub fn new_event(text: &Text, cals: &[Calendar], date: NaiveDate, start: &str, end: &str, all_day: bool, ws: usize) -> Editor {
        let mut e = Editor::base(text, cals, date, ws);
        e.all_day = all_day;
        e.end_date = if !start.is_empty() && !end.is_empty() && end < start { model::add_days(date, 1) } else { date };
        e.fields[F_START as usize].set(start);
        e.fields[F_END as usize].set(end);
        e.span = model::days_between(e.date, e.end_date);
        e.duration = match (model::minutes_of(start), model::minutes_of(end)) {
            (Some(s), Some(t)) => e.span as i32 * model::DAY_MINUTES + t - s,
            _ => 60,
        };
        e.reminders = if all_day { Vec::new() } else { vec![10] };
        e.fill_form("", date);
        e.focus = Some(F_TITLE);
        e.fields[F_TITLE as usize].focused = true;
        e
    }

    pub fn edit_event(text: &Text, cals: &[Calendar], it: &Item, read_only: bool, ws: usize) -> Editor {
        let mut e = Editor::base(text, cals, it.date, ws);
        e.read_only = read_only;
        e.title = if read_only { it.title.clone() } else { i18n::t("plugin.calendar.dialog.editTitle").to_string() };
        if let Some(i) = e.cals.iter().position(|c| c.id == it.calendar_id) {
            e.calendar = i;
        }
        e.all_day = it.all_day;
        e.date = it.date;
        e.end_date = it.end_date;
        e.span = model::days_between(it.date, it.end_date);
        e.duration = match (model::minutes_of(&it.start_time), model::minutes_of(&it.end_time)) {
            (Some(s), Some(t)) => e.span as i32 * model::DAY_MINUTES + t - s,
            _ => 60,
        };
        e.fields[F_TITLE as usize].set(&it.title);
        e.fields[F_START as usize].set(&it.start_time);
        e.fields[F_END as usize].set(&it.end_time);
        e.fields[F_LOCATION as usize].set(&it.location);
        e.notes.set_text(&it.description, text);
        e.reminders = it.reminders.clone();
        e.reminders.sort_unstable();
        e.fill_form(&it.rrule, it.date);
        e.item = Some(Box::new(it.clone()));
        e
    }

    fn fill_form(&mut self, rrule: &str, date: NaiveDate) {
        self.form = model::form_from_rule(rrule, date);
        self.custom = self.form.freq == Freq::Custom;
        self.fields[F_INTERVAL as usize].set(&self.form.interval.to_string());
        self.fields[F_COUNT as usize].set(&self.form.count.max(1).to_string());
    }

    fn field(&self, f: u8) -> &TextField {
        &self.fields[f as usize]
    }

    fn repeat_on(&self) -> bool {
        !matches!(self.form.freq, Freq::None | Freq::Custom)
    }

    fn repeat_menu(&self) -> Vec<Freq> {
        Freq::MENU.into_iter().filter(|f| *f != Freq::Custom || self.custom).collect()
    }

    fn month_modes(&self) -> [String; 2] {
        let wd = model::weekday_name(model::weekday0(self.date));
        let nth = model::nth_weekday(self.date);
        let second = if nth == -1 {
            i18n::tf("plugin.calendar.repeat.onLastWeekday", &[("weekday", wd)])
        } else {
            i18n::tf("plugin.calendar.repeat.onWeekday", &[("n", &nth.to_string()), ("weekday", wd)])
        };
        [i18n::tf("plugin.calendar.repeat.onDay", &[("day", &self.date.day().to_string())]), second]
    }

    fn ends_label(e: Ends) -> &'static str {
        i18n::t(match e {
            Ends::Never => "plugin.calendar.repeat.never",
            Ends::Until => "plugin.calendar.repeat.onDate",
            Ends::Count => "plugin.calendar.repeat.afterCount",
        })
    }

    fn unit_label(i: usize) -> &'static str {
        i18n::t(["plugin.calendar.reminder.unitMinutes", "plugin.calendar.reminder.unitHours", "plugin.calendar.reminder.unitDays", "plugin.calendar.reminder.unitWeeks"][i.min(3)])
    }

    fn presets_left(&self) -> Vec<i64> {
        model::REMINDER_PRESETS.iter().copied().filter(|m| !self.reminders.contains(m)).collect()
    }

    // ---------- Layout ----------

    pub fn layout(&mut self, text: &Text, win: (f32, f32)) {
        self.win = win;
        let w = Modal::body_width(win.0, true);
        let mut l = std::mem::take(&mut self.lay);
        l.labels.clear();
        l.fields.clear();
        l.selects.clear();
        l.dates.clear();
        l.weekday_chips.clear();
        l.reminder_chips.clear();
        l.buttons.clear();
        l.no_reminders = None;
        l.repeat_box = None;
        let mut y = 0.0;
        let label = |l: &mut Lay, y: &mut f32, x: f32, t: &'static str| {
            l.labels.push(Label { y: *y, x, text: i18n::t(t) });
            *y += field::LABEL_H + field::LABEL_GAP;
        };
        label(&mut l, &mut y, 0.0, "plugin.calendar.dialog.titleField");
        l.fields.push((F_TITLE, (0.0, y, w, CONTROL_H)));
        y += CONTROL_H + GAP;
        label(&mut l, &mut y, 0.0, "plugin.calendar.dialog.calendarField");
        l.selects.push((S_CALENDAR, (0.0, y, w, CONTROL_H)));
        y += CONTROL_H + GAP;
        let th = self.toggle.layout(text, w);
        l.toggle = (0.0, y, w, th);
        y += th + GAP;
        // Starts and ends: the date, then the time (hidden all day).
        let date_w = if self.all_day { w } else { ((w - 8.0) * 1.3 / 2.3).floor() };
        for (lab, d, f) in [("plugin.calendar.dialog.startField", D_START, F_START), ("plugin.calendar.dialog.endField", D_END, F_END)] {
            label(&mut l, &mut y, 0.0, lab);
            l.dates.push((d, (0.0, y, date_w, CONTROL_H)));
            if !self.all_day {
                l.fields.push((f, (date_w + 8.0, y, w - date_w - 8.0, CONTROL_H)));
            }
            y += CONTROL_H + GAP;
        }
        label(&mut l, &mut y, 0.0, "plugin.calendar.dialog.repeatField");
        l.selects.push((S_REPEAT, (0.0, y, w, CONTROL_H)));
        y += CONTROL_H + GAP;
        if self.repeat_on() {
            let top = y;
            let x = 14.0;
            let bw = w - x;
            let every = i18n::t("plugin.calendar.repeat.everyLabel");
            let ew = text.width(every, 13.0, Weight::Regular);
            l.every = (x, y);
            l.fields.push((F_INTERVAL, (x + ew + 8.0, y, NUMBER_W, CONTROL_H)));
            l.unit = (x + ew + 8.0 + NUMBER_W + 8.0, y);
            y += CONTROL_H + BOX_GAP;
            if self.form.freq == Freq::Weekly {
                label(&mut l, &mut y, x, "plugin.calendar.repeat.onDays");
                let order = model::weekday_order(self.ws);
                let widths = order.iter().map(|&i| data::chip_width(text, model::weekday_name(i), false, false));
                let bottom = data::flow(widths, x, y, bw, CHIP_H, 6.0, &mut self.flow);
                l.weekday_chips.extend(order.iter().zip(self.flow.iter()).map(|(&i, &r)| (i, r)));
                y = bottom + BOX_GAP;
            }
            if self.form.freq == Freq::Monthly {
                label(&mut l, &mut y, x, "plugin.calendar.repeat.monthMode");
                l.selects.push((S_MONTH, (x, y, bw, CONTROL_H)));
                y += CONTROL_H + BOX_GAP;
            }
            label(&mut l, &mut y, x, "plugin.calendar.repeat.ends");
            l.selects.push((S_ENDS, (x, y, bw, CONTROL_H)));
            y += CONTROL_H + BOX_GAP;
            match self.form.ends {
                Ends::Until => {
                    label(&mut l, &mut y, x, "plugin.calendar.repeat.untilField");
                    l.dates.push((D_UNTIL, (x, y, bw.min(260.0), CONTROL_H)));
                    y += CONTROL_H + BOX_GAP;
                }
                Ends::Count => {
                    label(&mut l, &mut y, x, "plugin.calendar.repeat.countField");
                    l.fields.push((F_COUNT, (x, y, NUMBER_W, CONTROL_H)));
                    y += CONTROL_H + BOX_GAP;
                }
                Ends::Never => {}
            }
            y -= BOX_GAP;
            l.repeat_box = Some((top, y));
            y += GAP;
        }
        label(&mut l, &mut y, 0.0, "plugin.calendar.dialog.remindersField");
        if self.reminders.is_empty() {
            l.no_reminders = Some((0.0, y));
            y += 20.0 + 8.0;
        } else {
            let widths: Vec<f32> = self.reminders.iter().map(|m| data::chip_width(text, &model::reminder_text(*m), false, true)).collect();
            let bottom = data::flow(widths, 0.0, y, w, CHIP_H, 6.0, &mut self.flow);
            l.reminder_chips.extend(self.flow.iter().copied());
            y = bottom + 8.0;
        }
        l.selects.push((S_ADD, (0.0, y, w, CONTROL_H)));
        y += CONTROL_H + 8.0;
        let unit_w = (w - NUMBER_W - 8.0 - 32.0 - 8.0).min(220.0);
        l.fields.push((F_AMOUNT, (0.0, y, NUMBER_W, CONTROL_H)));
        l.selects.push((S_UNIT, (NUMBER_W + 8.0, y, unit_w, CONTROL_H)));
        l.add_custom = (NUMBER_W + 8.0 + unit_w + 8.0, y + 2.0, 32.0, 32.0);
        y += CONTROL_H + GAP;
        label(&mut l, &mut y, 0.0, "plugin.calendar.dialog.locationField");
        l.fields.push((F_LOCATION, (0.0, y, w, CONTROL_H)));
        y += CONTROL_H + GAP;
        label(&mut l, &mut y, 0.0, "plugin.calendar.dialog.notesField");
        // The notes field grows with its text, three lines at least.
        if self.notes.rect().2 != w {
            self.notes.set_rect((0.0, 0.0, w, 80.0), text);
        }
        let nh = self.notes.height(3);
        l.notes = (0.0, y, w, nh);
        y += nh + GAP + 4.0;
        // Delete and Export at the start, Cancel and Save at the end.
        let mut x = 0.0;
        if self.item.is_some() && !self.read_only {
            l.buttons.push((B_DELETE, (x, y, 32.0, 32.0)));
            x += 36.0;
        }
        if self.item.is_some() {
            l.buttons.push((B_EXPORT, (x, y, 32.0, 32.0)));
        }
        let mut right = w;
        if !self.read_only {
            let sw = save_button().width(text);
            l.buttons.push((B_SAVE, (right - sw, y, sw, ACTIONS_H)));
            right -= sw + 8.0;
        }
        let cw = cancel_button().width(text);
        l.buttons.push((B_CANCEL, (right - cw, y, cw, ACTIONS_H)));
        y += ACTIONS_H;
        l.h = y;
        self.lay = l;
        self.modal = Modal::place(win, true, self.lay.h);
        self.scroll.layout(self.lay.h, self.modal.body.3);
    }

    /// A content rectangle on the screen.
    fn screen(&self, r: R) -> R {
        let b = self.modal.body;
        (b.0 + r.0, b.1 + r.1 - self.scroll.offset(), r.2, r.3)
    }

    // ---------- Painting ----------

    pub fn paint(&mut self, cv: &mut Canvas, text: &mut Text, win: (f32, f32), hits: &mut Vec<(R, Hit)>, hover: &dyn Fn(LHit) -> f32) {
        let m = self.modal;
        hits.push((m.card, Hit::L(LHit::Card)));
        m.paint(cv, text, win, &self.title, hover(LHit::Close));
        hits.push((m.close, Hit::L(LHit::Close)));
        let body = m.body;
        let push = |hits: &mut Vec<(R, Hit)>, r: R, h: LHit| {
            let y0 = r.1.max(body.1);
            let y1 = (r.1 + r.3).min(body.1 + body.3);
            if y1 > y0 {
                hits.push(((r.0, y0, r.2, y1 - y0), Hit::L(h)));
            }
        };
        for &(f, r) in &self.lay.fields {
            push(hits, self.screen(r), LHit::Field(f));
        }
        for &(s, r) in &self.lay.selects {
            push(hits, self.screen(r), LHit::Select(s));
        }
        for &(d, r) in &self.lay.dates {
            push(hits, self.screen(r), LHit::Date(d));
        }
        push(hits, self.screen(self.lay.toggle), LHit::Toggle(0));
        for &(wd, r) in &self.lay.weekday_chips {
            push(hits, self.screen(r), LHit::Chip(wd as u8));
        }
        for (k, &r) in self.lay.reminder_chips.iter().enumerate() {
            push(hits, data::chip_close_rect(self.screen(r)), LHit::ChipX(k as u8));
        }
        push(hits, self.screen(self.lay.add_custom), LHit::Button(B_ADD_CUSTOM));
        push(hits, self.screen(self.lay.notes), LHit::Field(F_NOTES));
        for &(b, r) in &self.lay.buttons {
            push(hits, self.screen(r), LHit::Button(b));
        }
        let notes_r = self.screen(self.lay.notes);
        self.notes.set_rect(notes_r, text);
        self.refresh_texts(text);
        if self.scroll.scrolls() {
            clipped(cv, body, |cv| self.paint_body(cv, text, hover));
            self.scroll.paint_bar(cv, (m.card.0, body.1, m.card.2 - 4.0, body.3));
        } else {
            self.paint_body(cv, text, hover);
        }
    }

    fn paint_body(&self, cv: &mut Canvas, text: &mut Text, hover: &dyn Fn(LHit) -> f32) {
        let th = theme::current();
        let muted = th.color("palette.muted");
        let fg = th.color("palette.text");
        let l = &self.lay;
        for lab in &l.labels {
            let r = self.screen((lab.x, lab.y, 400.0, field::LABEL_H));
            field::label(cv, text, r.0, r.1, Modal::body_width(self.win.0, true) - lab.x, lab.text);
        }
        if let Some((a, b)) = l.repeat_box {
            let r = self.screen((0.0, a, 2.0, b - a));
            fill_rect(cv, r.0, r.1, r.2, r.3, th.color("control.separator"));
            let (x, y) = l.every;
            let r = self.screen((x, y, 0.0, CONTROL_H));
            text.draw(cv, i18n::t("plugin.calendar.repeat.everyLabel"), r.0, (r.1 + CONTROL_H / 2.0 + 4.5).round(), 13.0, Weight::Regular, muted);
            let r = self.screen((l.unit.0, l.unit.1, 0.0, CONTROL_H));
            text.draw(cv, &self.unit_text.2, r.0, (r.1 + CONTROL_H / 2.0 + 4.5).round(), 13.0, Weight::Regular, muted);
        }
        for &(f, r) in &l.fields {
            let r = self.screen(r);
            let placeholder = match f {
                F_TITLE => i18n::t("plugin.calendar.dialog.titlePlaceholder"),
                F_LOCATION => i18n::t("plugin.calendar.dialog.locationPlaceholder"),
                F_START | F_END => "--:--",
                _ => "",
            };
            self.field(f).paint(cv, text, r, TEXT, placeholder);
        }
        let toggle = self.screen(l.toggle);
        self.toggle.paint(cv, text, toggle, if self.all_day { 1.0 } else { 0.0 }, hover(LHit::Toggle(0)));
        for &(d, r) in &l.dates {
            let r = self.screen(r);
            let label = &self.date_texts[d.min(2) as usize].2;
            let (ax, ay) = menu::select_button(cv, text, r, label, hover(LHit::Date(d)), false);
            icons::calendar(cv, ax, ay, 15.0, muted);
        }
        for &(s, r) in &l.selects {
            let r = self.screen(r);
            let label: &str = match s {
                S_CALENDAR => &self.calendar_text.1,
                S_REPEAT => i18n::t(self.form.freq.key()),
                S_MONTH => &self.month_text.1[self.form.month_weekday as usize],
                S_ENDS => Self::ends_label(self.form.ends),
                S_ADD => i18n::t("plugin.calendar.reminder.add"),
                _ => Self::unit_label(self.unit),
            };
            let (ax, ay) = menu::select_button(cv, text, r, label, hover(LHit::Select(s)), false);
            icons::chevron_down(cv, ax, ay, 16.0, muted);
        }
        for &(wd, r) in &l.weekday_chips {
            let r = self.screen(r);
            data::chip(cv, text, r, model::weekday_name(wd), None, self.form.byday[wd], hover(LHit::Chip(wd as u8)), None);
        }
        for (k, &r) in l.reminder_chips.iter().enumerate() {
            let r = self.screen(r);
            if let Some(m) = self.reminders.get(k) {
                data::chip(cv, text, r, &model::reminder_text(*m), None, false, 0.0, Some(hover(LHit::ChipX(k as u8))));
            }
        }
        if let Some((x, y)) = l.no_reminders {
            let r = self.screen((x, y, 0.0, 20.0));
            text.draw(cv, i18n::t("plugin.calendar.reminder.none"), r.0, r.1 + 14.0, 13.0, Weight::Regular, muted);
        }
        let r = self.screen(l.add_custom);
        button::tool_button(cv, r.0 + 16.0, r.1 + 16.0, 32.0, icons::plus, fg, hover(LHit::Button(B_ADD_CUSTOM)));
        self.notes.paint(cv, text, i18n::t("plugin.calendar.dialog.notesPlaceholder"));
        for &(b, r) in &l.buttons {
            let r = self.screen(r);
            let hv = hover(LHit::Button(b));
            match b {
                B_DELETE => button::tool_button(cv, r.0 + 16.0, r.1 + 16.0, 32.0, icons::trash, lite_ui::color::mix(muted, th.color("palette.danger"), hv), hv),
                B_EXPORT => button::tool_button(cv, r.0 + 16.0, r.1 + 16.0, 32.0, icons::download, muted, hv),
                B_SAVE => save_button().paint(cv, text, r, hv),
                _ => cancel_button().paint(cv, text, r, hv),
            }
        }
    }

    // ---------- Editing ----------

    fn set_focus(&mut self, f: Option<u8>) {
        if self.focus == f {
            return;
        }
        if let Some(old) = self.focus {
            self.blurred(old);
        }
        for (i, field) in self.fields.iter_mut().enumerate() {
            field.focused = f == Some(i as u8);
        }
        self.notes.focused = f == Some(F_NOTES);
        self.focus = f;
    }

    /// A field lost the keyboard: times are read (moving the start keeps the
    /// length, LiteAura's `change` handlers).
    fn blurred(&mut self, f: u8) {
        match f {
            F_START => {
                let s = model::minutes_of(self.field(F_START).text());
                let e = model::minutes_of(self.field(F_END).text());
                if let Some(s) = s {
                    self.fields[F_START as usize].set(&model::hhmm(s));
                    let end_abs = s + self.duration;
                    if e.is_some() || self.duration > 0 {
                        self.fields[F_END as usize].set(&model::hhmm(end_abs.rem_euclid(model::DAY_MINUTES)));
                        self.end_date = model::add_days(self.date, end_abs.div_euclid(model::DAY_MINUTES) as i64);
                        self.span = model::days_between(self.date, self.end_date);
                    }
                }
            }
            F_END => {
                let s = model::minutes_of(self.field(F_START).text());
                if let Some(e) = model::minutes_of(self.field(F_END).text()) {
                    self.fields[F_END as usize].set(&model::hhmm(e));
                    if let Some(s) = s {
                        self.duration = self.span as i32 * model::DAY_MINUTES + e - s;
                    }
                }
            }
            F_INTERVAL => {
                let n: u32 = self.field(F_INTERVAL).text().parse().unwrap_or(1);
                self.form.interval = n.clamp(1, 999);
                self.fields[F_INTERVAL as usize].set(&self.form.interval.to_string());
            }
            F_COUNT => {
                let n: u32 = self.field(F_COUNT).text().parse().unwrap_or(1);
                self.form.count = n.clamp(1, 999);
                self.fields[F_COUNT as usize].set(&self.form.count.to_string());
            }
            _ => {}
        }
    }

    pub fn set_date(&mut self, text: &Text, which: u8, d: NaiveDate) {
        match which {
            D_START => {
                self.date = d;
                self.end_date = model::add_days(d, self.span);
            }
            D_END => {
                self.end_date = d;
                self.span = model::days_between(self.date, d).max(0);
            }
            _ => self.form.until = Some(d),
        }
        self.layout(text, self.win);
    }

    pub fn menu_pick(&mut self, text: &Text, which: u8, i: usize) {
        match which {
            S_CALENDAR => self.calendar = i.min(self.cals.len().saturating_sub(1)),
            S_REPEAT => {
                if let Some(f) = self.repeat_menu().get(i) {
                    self.form.freq = *f;
                }
            }
            S_MONTH => self.form.month_weekday = i == 1,
            S_ENDS => self.form.ends = [Ends::Never, Ends::Until, Ends::Count][i.min(2)],
            S_ADD => {
                if let Some(&m) = self.presets_left().get(i) {
                    self.add_reminder(m);
                }
            }
            _ => self.unit = i.min(3),
        }
        self.layout(text, self.win);
    }

    fn add_reminder(&mut self, m: i64) {
        if !self.reminders.contains(&m) {
            self.reminders.push(m);
            self.reminders.sort_unstable();
        }
    }

    /// The editor's values as a patch, or the message saying what is wrong.
    fn payload(&mut self) -> Result<Patch, &'static str> {
        if let Some(f) = self.focus {
            self.blurred(f);
        }
        let title = self.field(F_TITLE).text().trim().to_string();
        if title.is_empty() {
            return Err("plugin.calendar.toast.titleRequired");
        }
        if self.end_date < self.date {
            return Err("plugin.calendar.toast.endBeforeStart");
        }
        let time = |f: u8| -> String {
            if self.all_day {
                String::new()
            } else {
                model::minutes_of(self.field(f).text()).map(model::hhmm).unwrap_or_default()
            }
        };
        let (start, end) = (time(F_START), time(F_END));
        if !start.is_empty() && !end.is_empty() && self.end_date == self.date && end < start {
            return Err("plugin.calendar.toast.endBeforeStart");
        }
        let mut form = self.form.clone();
        form.interval = self.field(F_INTERVAL).text().parse().unwrap_or(1).max(1);
        form.count = self.field(F_COUNT).text().parse().unwrap_or(1).max(1);
        Ok(Patch {
            title: Some(title),
            description: Some(self.notes.text().trim().to_string()),
            location: Some(self.field(F_LOCATION).text().trim().to_string()),
            date: Some(model::iso(self.date)),
            end_date: Some(model::iso(self.end_date)),
            start_time: Some(start),
            end_time: Some(end),
            all_day: Some(self.all_day),
            calendar: self.cals.get(self.calendar).map(|c| c.id.clone()),
            rrule: Some(model::rule_from_form(&form, self.date)),
            reminders: Some(self.reminders.clone()),
        })
    }

    pub fn release(&mut self) {
        self.notes.release();
    }
}

fn save_button() -> Button<'static> {
    Button::new(i18n::t("plugin.calendar.dialog.save"), ButtonKind::Primary).icon(icons::check).size(TEXT)
}

fn cancel_button() -> Button<'static> {
    Button::new(i18n::t("plugin.calendar.dialog.cancel"), ButtonKind::Ghost).icon(icons::close).size(TEXT)
}

/// Takes the editor off the layers (to work on it beside the rest of the app);
/// [`put_back`] returns it.
fn take(c: &mut Cal) -> Option<Box<Editor>> {
    match c.layers.pop() {
        Some(crate::Layer::Editor(e)) => Some(e),
        Some(other) => {
            c.layers.push(other);
            None
        }
        None => None,
    }
}

fn put_back(c: &mut Cal, e: Box<Editor>) {
    c.layers.push(crate::Layer::Editor(e));
}

/// Saves the editor (taken off the layers): a new event, or the change of the
/// one edited (asking the scope for a recurring one). A wrong value keeps it open.
fn save(c: &mut Cal, cx: &mut Cx<Cal>, mut e: Box<Editor>) {
    let patch = match e.payload() {
        Ok(p) => p,
        Err(key) => {
            put_back(c, e);
            c.show_toast(i18n::t(key).to_string(), true);
            c.mark_all(cx);
            return;
        }
    };
    c.popup = None;
    c.fx.reset();
    match e.item {
        Some(it) => {
            let mut patch = patch;
            // An occurrence edit leaves the rule alone unless it was changed.
            if it.exception || patch.rrule.as_deref() == Some(it.rrule.as_str()) {
                patch.rrule = None;
            }
            if patch.calendar.as_deref() == Some(it.calendar_id.as_str()) {
                patch.calendar = None;
            }
            c.change_item(cx, &it, patch);
        }
        None => c.create_item(cx, patch),
    }
    c.mark_all(cx);
}

pub fn press(c: &mut Cal, cx: &mut Cx<Cal>, h: LHit, x: f32, y: f32) {
    let Some(mut e) = take(c) else { return };
    let text = &c.text;
    let anchor = screen_rect(&e, h);
    match h {
        LHit::Close | LHit::Button(B_CANCEL) => {
            c.popup = None;
            c.fx.reset();
            return c.mark_all(cx);
        }
        LHit::Button(B_SAVE) => return save(c, cx, e),
        LHit::Button(B_DELETE) => {
            if let Some(it) = e.item.take() {
                c.delete_item(cx, &it);
            }
            return;
        }
        LHit::Button(B_EXPORT) => {
            let id = e.item.as_ref().map(|it| it.event_id.clone());
            put_back(c, e);
            if let Some(id) = id {
                c.ask_export(cx, ChooseFor::ExportEvent(id));
            }
            return c.mark_all(cx);
        }
        LHit::Button(B_ADD_CUSTOM) => {
            e.set_focus(None);
            if let Ok(v) = e.field(F_AMOUNT).text().trim().parse::<i64>() {
                e.add_reminder(model::reminder_minutes(v, e.unit));
                e.fields[F_AMOUNT as usize].set("");
            }
            e.layout(text, e.win);
        }
        LHit::Field(F_NOTES) => {
            e.set_focus(Some(F_NOTES));
            e.notes.press(x, y, false, text);
        }
        LHit::Field(f) => {
            e.set_focus(Some(f));
            if let Some(r) = anchor {
                e.fields[f as usize].click(text, r, x, TEXT);
            }
        }
        LHit::Toggle(_) => {
            e.set_focus(None);
            e.all_day = !e.all_day;
            e.layout(text, e.win);
        }
        LHit::Chip(wd) => {
            let wd = wd as usize % 7;
            e.form.byday[wd] = !e.form.byday[wd];
        }
        LHit::ChipX(k) => {
            if (k as usize) < e.reminders.len() {
                e.reminders.remove(k as usize);
            }
            e.layout(text, e.win);
        }
        LHit::Date(d) => {
            e.set_focus(None);
            let value = match d {
                D_START => e.date,
                D_END => e.end_date,
                _ => e.form.until.unwrap_or(e.date),
            };
            put_back(c, e);
            if let Some(r) = anchor {
                c.open_date_popup(DateFor::Editor(d), r, value);
            }
            return c.mark_all(cx);
        }
        LHit::Select(s) => {
            e.set_focus(None);
            let (items, sel): (Vec<String>, Option<usize>) = match s {
                S_CALENDAR => (e.cals.iter().map(|c| model::calendar_name(c).to_string()).collect(), Some(e.calendar)),
                S_REPEAT => {
                    let menu = e.repeat_menu();
                    (menu.iter().map(|f| i18n::t(f.key()).to_string()).collect(), menu.iter().position(|f| *f == e.form.freq))
                }
                S_MONTH => (e.month_modes().to_vec(), Some(e.form.month_weekday as usize)),
                S_ENDS => {
                    let all = [Ends::Never, Ends::Until, Ends::Count];
                    (all.iter().map(|x| Editor::ends_label(*x).to_string()).collect(), all.iter().position(|x| *x == e.form.ends))
                }
                S_ADD => (e.presets_left().iter().map(|m| model::reminder_text(*m)).collect(), None),
                _ => ((0..4).map(|i| Editor::unit_label(i).to_string()).collect(), Some(e.unit)),
            };
            put_back(c, e);
            if let (Some(r), false) = (anchor, items.is_empty()) {
                c.open_menu_popup(MenuFor::Editor(s), r, &items, sel);
            }
            return c.mark_all(cx);
        }
        LHit::Card => {
            if let Some(f) = e.focus {
                e.set_focus(None);
                if matches!(f, F_START | F_INTERVAL | F_COUNT) {
                    e.layout(text, e.win);
                }
            }
        }
        _ => {}
    }
    put_back(c, e);
    c.mark_all(cx);
}

/// The screen rectangle of a part of the editor (where popups open, where a
/// click places the cursor).
fn screen_rect(e: &Editor, h: LHit) -> Option<R> {
    let l = &e.lay;
    let r = match h {
        LHit::Field(f) => l.fields.iter().find(|(k, _)| *k == f).map(|(_, r)| *r),
        LHit::Select(s) => l.selects.iter().find(|(k, _)| *k == s).map(|(_, r)| *r),
        LHit::Date(d) => l.dates.iter().find(|(k, _)| *k == d).map(|(_, r)| *r),
        _ => None,
    }?;
    Some(e.screen(r))
}

pub fn key(c: &mut Cal, cx: &mut Cx<Cal>, k: Key) {
    use keys::code;
    if k.code == code::ESC {
        return c.close_layer(cx);
    }
    let Some(mut e) = take(c) else { return };
    if k.ctrl && k.letter == Some('s') && !e.read_only {
        return save(c, cx, e);
    }
    let text = &c.text;
    if k.code == code::TAB {
        let order: Vec<u8> = e.lay.fields.iter().map(|(f, _)| *f).chain(std::iter::once(F_NOTES)).collect();
        let at = e.focus.and_then(|f| order.iter().position(|x| *x == f));
        let next = match at {
            Some(i) if k.shift => order[(i + order.len() - 1) % order.len()],
            Some(i) => order[(i + 1) % order.len()],
            None => order[0],
        };
        e.set_focus(Some(next));
        e.layout(text, e.win);
        reveal(&mut e, next);
    } else {
        match e.focus {
            Some(F_NOTES) => {
                if e.notes.key(k, text) == TaEvent::Changed {
                    e.layout(text, e.win);
                }
            }
            Some(f) => match e.fields[f as usize].key(k) {
                FieldEvent::Submit if f == F_AMOUNT => {
                    put_back(c, e);
                    return press(c, cx, LHit::Button(B_ADD_CUSTOM), 0.0, 0.0);
                }
                FieldEvent::Submit if !e.read_only => return save(c, cx, e),
                FieldEvent::Changed if f == F_INTERVAL => e.layout(text, e.win),
                _ => {}
            },
            None if k.code == code::ENTER && !e.read_only => return save(c, cx, e),
            None => {}
        }
    }
    put_back(c, e);
    c.mark_all(cx);
}

/// Scrolls the body so field `f` shows.
fn reveal(e: &mut Editor, f: u8) {
    let r = if f == F_NOTES { Some(e.lay.notes) } else { e.lay.fields.iter().find(|(k, _)| *k == f).map(|(_, r)| *r) };
    if let Some(r) = r {
        e.scroll.reveal(r.1 - 24.0, r.1 + r.3 + 8.0);
    }
}
