//! The pages that open over the tabs: the alarm editor (time, repeat days,
//! label, sound, snooze), the new timer form (duration, label, sound, save as
//! preset) and the city search. LiteAura shows them as modal dialogs; in a
//! small window a page with a back button keeps every field reachable.

use lite_clock_core::cities::{self, Place};
use lite_clock_core::store::{self, Alarm, AlarmPatch, SOUNDS};
use lite_ui::app::Cx;
use lite_ui::field::{self, FieldEvent, Spin, TextField};
use lite_ui::geom::inflate;
use lite_ui::menu;
use lite_ui::icons::IconFn;
use lite_ui::button::{self, ButtonKind};
use lite_ui::{data, dialog, editorial, i18n, keys, Canvas, Key, Weight, R};

use crate::model::{self, two, SNOOZE_CHOICES};
use crate::{alarms, icons, text_button, up, Clock, Hit, Page, HEADER, PAD, USER};

const SECTION: f32 = 12.5;
const FIELD_H: f32 = 36.0;
const FIELD_TEXT: f32 = 14.0;
const RESULT_H: f32 = 52.0;
const SELECT_H: f32 = 34.0;
/// Wheel pixels per step of a spinner.
const WHEEL_STEP: f32 = 18.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Focus {
    None,
    Spin(u8),
    Label,
}

/// The alarm editor and the timer form share their shape: spinners, a label,
/// sound, actions; the alarm adds repeat days and a snooze length.
pub struct Form {
    pub alarm: bool,
    pub editing: Option<Alarm>,
    pub spins: Vec<Spin>,
    pub spin_r: Vec<R>,
    pub days: i64,
    pub snooze: usize,
    pub label: TextField,
    pub sound: usize,
    pub focus: Focus,
    wheel: f32,
    sections: Vec<(f32, &'static str)>,
    day_names: [&'static str; 7],
    day_r: Vec<R>,
    sound_r: R,
    preview_r: R,
    snooze_labels: Vec<String>,
    snooze_r: R,
    label_r: R,
    actions: Vec<(R, Hit)>,
}

pub type AlarmForm = Form;
pub type TimerForm = Form;

pub struct ResultItem {
    pub place: Place,
    pub sub: String,
    pub time: String,
    pub r: R,
}

pub struct CitySearch {
    pub field: TextField,
    pub field_r: R,
    pub results: Vec<ResultItem>,
}

const ZERO: R = (0.0, 0.0, 0.0, 0.0);

/// A select control with its chevron.
fn select(cv: &mut Canvas, text: &mut lite_ui::Text, r: R, label: &str, hover: f32, open: bool) {
    let (x, y) = menu::select_button(cv, text, r, label, hover, open);
    lite_ui::icons::chevron_down(cv, x, y, 16.0, lite_ui::theme::current().color("palette.muted"));
}

impl Form {
    fn new(alarm: bool, editing: Option<Alarm>, spins: Vec<Spin>, sound: &str) -> Form {
        let mut label = TextField::new(editing.as_ref().map_or("", |a| a.label.as_str()));
        label.max_len = 80;
        Form {
            alarm,
            spin_r: vec![ZERO; spins.len()],
            spins,
            days: editing.as_ref().map_or(0, |a| a.days),
            snooze: editing.as_ref().and_then(|a| SNOOZE_CHOICES.iter().position(|&n| n == a.snooze_min)).unwrap_or(1),
            label,
            sound: SOUNDS.iter().position(|s| *s == sound).unwrap_or(0),
            focus: Focus::None,
            wheel: 0.0,
            sections: Vec::new(),
            day_names: alarms::weekday_names(),
            day_r: Vec::new(),
            sound_r: ZERO,
            preview_r: ZERO,
            snooze_labels: SNOOZE_CHOICES.iter().map(|n| i18n::tf("plugin.clock.editor.snoozeMinutes", &[("n", &n.to_string())])).collect(),
            snooze_r: ZERO,
            label_r: ZERO,
            actions: Vec::new(),
            editing,
        }
    }

    fn set_focus(&mut self, f: Focus) {
        if let Focus::Spin(i) = self.focus {
            if let Some(s) = self.spins.get_mut(i as usize) {
                s.blur();
            }
        }
        self.focus = f;
        self.label.focused = f == Focus::Label;
    }

    /// The next field for Tab (`back`: the previous one).
    fn next_focus(&self, back: bool) -> Focus {
        let n = self.spins.len() as i32 + 1;
        let at = match self.focus {
            Focus::Spin(i) => i as i32,
            Focus::Label => n - 1,
            Focus::None => if back { 0 } else { -1 },
        };
        let next = (at + if back { -1 } else { 1 }).rem_euclid(n);
        if next == n - 1 {
            Focus::Label
        } else {
            Focus::Spin(next as u8)
        }
    }

    fn duration_ms(&self) -> i64 {
        let v = |i: usize| self.spins.get(i).map_or(0, |s| s.value as i64);
        (v(0) * 3600 + v(1) * 60 + v(2)) * 1000
    }
}

fn section_label(cv: &mut Canvas, text: &mut lite_ui::Text, x: f32, y: f32, key: &str) {
    let th = lite_ui::theme::current();
    text.draw(cv, i18n::t(key), x, y.round(), SECTION, Weight::Medium, th.color("palette.muted"));
}

impl Clock {
    // ---------- Opening ----------

    pub fn open_alarm(&mut self, a: Option<Alarm>) {
        let (h, m) = match &a {
            Some(a) => (a.hour, a.minute),
            None => {
                use chrono::Timelike;
                // The next full hour, as LiteAura's editor.
                ((chrono::Local::now().hour() + 1) % 24, 0)
            }
        };
        let sound = a.as_ref().map_or(store::DEFAULT_ALARM_SOUND, |a| a.sound.as_str()).to_string();
        let mut f = Form::new(true, a, vec![Spin::new(h, 23, true), Spin::new(m, 59, true)], &sound);
        f.set_focus(Focus::Spin(0));
        self.page = Some(Page::Alarm(Box::new(f)));
    }

    pub fn open_timer(&mut self) {
        let mut f = Form::new(false, None, vec![Spin::new(0, 99, false), Spin::new(5, 59, true), Spin::new(0, 59, true)], store::DEFAULT_TIMER_SOUND);
        f.set_focus(Focus::Spin(1));
        self.page = Some(Page::Timer(Box::new(f)));
    }

    pub fn open_city(&mut self) {
        let mut field = TextField::default();
        field.focused = true;
        field.max_len = 60;
        self.page = Some(Page::City(Box::new(CitySearch { field, field_r: ZERO, results: Vec::new() })));
    }

    // ---------- Layout ----------

    pub fn layout_alarm_form(&mut self, f: &mut Form, top: f32) -> f32 {
        let (x, w) = self.column();
        f.sections.clear();
        let mut y = top;
        f.sections.push((y + 12.0, "plugin.clock.editor.time"));
        y += 22.0;
        let total = 2.0 * field::SPIN_W + 28.0;
        let sx = (x + (w - total) / 2.0).round();
        f.spin_r[0] = (sx, y, field::SPIN_W, field::SPIN_H);
        f.spin_r[1] = (sx + field::SPIN_W + 28.0, y, field::SPIN_W, field::SPIN_H);
        y += field::SPIN_H + 16.0;
        f.sections.push((y + 12.0, "plugin.clock.editor.repeat"));
        y += 22.0;
        let widths: Vec<f32> = f.day_names.iter().map(|d| data::chip_width(&self.text, d, false, false).max(44.0)).collect();
        data::flow(widths, x, y, w, data::CHIP_H, 6.0, &mut f.day_r);
        if f.day_r.iter().any(|r| r.1 > y) {
            // Narrow: a week is one line, in equal parts.
            let cell = (w - 6.0 * 4.0) / 7.0;
            for (i, r) in f.day_r.iter_mut().enumerate() {
                *r = (x + i as f32 * (cell + 4.0), y, cell, data::CHIP_H);
            }
        }
        y += data::CHIP_H + 16.0;
        self.layout_form_tail(f, x, w, y)
    }

    pub fn layout_timer_form(&mut self, f: &mut Form, top: f32) -> f32 {
        let (x, w) = self.column();
        f.sections.clear();
        let mut y = top;
        f.sections.push((y + 12.0, "plugin.clock.editor.duration"));
        y += 22.0;
        let unit = 34.0;
        let col = field::SPIN_W - 8.0;
        let total = 3.0 * (col + unit) + 2.0 * 6.0;
        let sx = (x + (w - total) / 2.0).round();
        for i in 0..3 {
            f.spin_r[i] = (sx + i as f32 * (col + unit + 6.0), y, col, field::SPIN_H);
        }
        y += field::SPIN_H + 16.0;
        self.layout_form_tail(f, x, w, y)
    }

    /// Label, sound, (snooze), actions; and the hit areas of the whole form.
    fn layout_form_tail(&mut self, f: &mut Form, x: f32, w: f32, y: f32) -> f32 {
        let mut y = y;
        f.sections.push((y + 12.0, "plugin.clock.editor.label"));
        y += 22.0;
        f.label_r = (x, y, w, FIELD_H);
        y += FIELD_H + 16.0;
        f.sections.push((y + 12.0, "plugin.clock.editor.sound"));
        y += 22.0;
        f.sound_r = (x, y, w - 38.0, SELECT_H);
        f.preview_r = (x + w - 32.0, y + 1.0, 32.0, 32.0);
        y += SELECT_H + 16.0;
        if f.alarm {
            f.sections.push((y + 12.0, "plugin.clock.editor.snooze"));
            y += 22.0;
            f.snooze_r = (x, y, w, SELECT_H);
            y += SELECT_H + 16.0;
        } else {
            f.snooze_r = ZERO;
        }
        // Actions: a side action on the left, Cancel and the main one on the right.
        y += 6.0;
        f.actions.clear();
        let (main_label, main_icon): (&str, IconFn) = if f.alarm { (i18n::t("plugin.clock.action.save"), lite_ui::icons::check) } else { (i18n::t("plugin.clock.timers.start"), icons::play) };
        let main_w = text_button(main_label, Some(main_icon), ButtonKind::Primary).width(&self.text).max(96.0);
        let cancel_w = text_button(i18n::t("plugin.clock.action.cancel"), None, ButtonKind::Secondary).width(&self.text).max(80.0);
        let main = (x + w - main_w, y, main_w, 36.0);
        let cancel = (main.0 - 8.0 - cancel_w, y, cancel_w, 36.0);
        f.actions.push((cancel, Hit::Cancel));
        f.actions.push((main, Hit::Save));
        let side = if f.alarm {
            f.editing.as_ref().map(|_| (i18n::t("plugin.clock.action.delete"), icons::trash as IconFn, Hit::Delete))
        } else {
            Some((i18n::t("plugin.clock.timers.savePreset"), icons::star as IconFn, Hit::SavePreset))
        };
        if let Some((label, icon, hit)) = side {
            let sw = text_button(label, Some(icon), ButtonKind::Ghost).width(&self.text);
            // On a narrow window the side action keeps its icon only.
            let sw = if x + sw + 8.0 > cancel.0 { 36.0 } else { sw };
            f.actions.push(((x, y, sw, 36.0), hit));
        }
        y += 36.0;

        for (i, r) in f.spin_r.iter().enumerate() {
            let p = field::spin_parts(*r);
            let i = i as u8;
            self.hits.push((p.up, Hit::SpinUp(i), true));
            self.hits.push((p.value, Hit::SpinValue(i), true));
            self.hits.push((p.down, Hit::SpinDown(i), true));
        }
        for (i, r) in f.day_r.iter().enumerate() {
            self.hits.push((*r, Hit::Day(i as u8), true));
        }
        self.hits.push((f.label_r, Hit::Label, true));
        self.hits.push((f.sound_r, Hit::SoundMenu, true));
        self.hits.push((f.preview_r, Hit::Preview, true));
        if f.alarm {
            self.hits.push((f.snooze_r, Hit::SnoozeMenu, true));
        }
        for &(r, hit) in &f.actions {
            self.hits.push((r, hit, true));
        }
        y
    }

    pub fn layout_city(&mut self, c: &mut CitySearch, top: f32) -> f32 {
        c.field_r = (crate::LEFT + 34.0, 10.0, (self.w - crate::LEFT - PAD - 34.0).max(60.0), 32.0);
        self.hits.push((c.field_r, Hit::Search, false));
        let mut y = top;
        for (i, item) in c.results.iter_mut().enumerate() {
            item.r = (6.0, y, self.w - 12.0, RESULT_H);
            self.hits.push((item.r, Hit::Result(i as u16), true));
            y += RESULT_H;
        }
        if c.results.is_empty() && !c.field.is_empty() {
            y += 40.0;
        }
        y
    }

    // ---------- Painting ----------

    fn paint_form_common(&mut self, cv: &mut Canvas, f: &Form, off: f32) {
        let th = lite_ui::theme::current();
        let (x, _) = self.column();
        for &(y, key) in &f.sections {
            section_label(cv, &mut self.text, x + 2.0, y - off, key);
        }
        for (i, (r, s)) in f.spin_r.iter().zip(&f.spins).enumerate() {
            let i = i as u8;
            let hover = [self.fx.get(Hit::SpinUp(i)), self.fx.get(Hit::SpinValue(i)), self.fx.get(Hit::SpinDown(i))];
            field::spin(cv, &mut self.text, up(*r, off), two(s.value), f.focus == Focus::Spin(i), hover);
        }
        f.label.paint(cv, &mut self.text, up(f.label_r, off), FIELD_TEXT, i18n::t(if f.alarm { "plugin.clock.editor.labelPlaceholder" } else { "plugin.clock.editor.timerLabelPlaceholder" }));
        let open = |snooze: bool| self.menu.as_ref().is_some_and(|m| m.1 == snooze);
        let (sound, snooze) = (open(false), open(true));
        select(cv, &mut self.text, up(f.sound_r, off), i18n::tn("plugin.clock.sound", SOUNDS[f.sound]), self.fx.get(Hit::SoundMenu), sound);
        let p = up(f.preview_r, off);
        button::tool_button(cv, p.0 + p.2 / 2.0, p.1 + p.3 / 2.0, 30.0, icons::play, th.color("palette.accent"), self.fx.get(Hit::Preview));
        if f.alarm {
            select(cv, &mut self.text, up(f.snooze_r, off), &f.snooze_labels[f.snooze], self.fx.get(Hit::SnoozeMenu), snooze);
        }
        for &(r, hit) in &f.actions {
            let r = up(r, off);
            let (label, icon, kind): (&str, Option<IconFn>, ButtonKind) = match hit {
                Hit::Cancel => (i18n::t("plugin.clock.action.cancel"), None, ButtonKind::Secondary),
                Hit::Save if f.alarm => (i18n::t("plugin.clock.action.save"), Some(lite_ui::icons::check), ButtonKind::Primary),
                Hit::Save => (i18n::t("plugin.clock.timers.start"), Some(icons::play), ButtonKind::Primary),
                Hit::Delete => (i18n::t("plugin.clock.action.delete"), Some(icons::trash), ButtonKind::Danger),
                _ => (i18n::t("plugin.clock.timers.savePreset"), Some(icons::star), ButtonKind::Ghost),
            };
            let label = if r.2 <= 36.0 { "" } else { label };
            text_button(label, icon, kind).paint(cv, &mut self.text, r, self.fx.get(hit));
        }
    }

    pub fn paint_alarm_form(&mut self, cv: &mut Canvas, f: &Form, off: f32) {
        self.paint_form_common(cv, f, off);
        let th = lite_ui::theme::current();
        // The colon between hours and minutes.
        if let [a, b] = f.spin_r[..] {
            let v = field::spin_parts(up(a, off)).value;
            let cx = (a.0 + a.2 + b.0) / 2.0;
            self.text.draw_center(cv, ":", cx, (v.1 + v.3 / 2.0 + 11.0).round(), 30.0, Weight::Medium, th.color("palette.muted"));
        }
        for (i, r) in f.day_r.iter().enumerate() {
            let on = f.days & (1 << i) != 0;
            data::chip(cv, &mut self.text, up(*r, off), f.day_names[i], None, on, self.fx.get(Hit::Day(i as u8)), None);
        }
    }

    pub fn paint_timer_form(&mut self, cv: &mut Canvas, f: &Form, off: f32) {
        self.paint_form_common(cv, f, off);
        let th = lite_ui::theme::current();
        let units = ["plugin.clock.editor.h", "plugin.clock.editor.m", "plugin.clock.editor.s"];
        for (r, key) in f.spin_r.iter().zip(units) {
            let v = field::spin_parts(up(*r, off)).value;
            self.text.draw(cv, i18n::t(key), v.0 + v.2 + 6.0, (v.1 + v.3 / 2.0 + 5.0).round(), 13.0, Weight::Regular, th.color("palette.muted"));
        }
    }

    pub fn paint_city(&mut self, cv: &mut Canvas, c: &CitySearch, off: f32) {
        let th = lite_ui::theme::current();
        let fg = th.color("palette.text");
        let muted = th.color("palette.muted");
        if c.results.is_empty() {
            if !c.field.is_empty() {
                let y = HEADER + 34.0 - off;
                self.text.draw_center(cv, i18n::t("plugin.clock.world.noResults"), self.w / 2.0, y, 14.0, Weight::Regular, muted);
            }
            return;
        }
        let n = c.results.len();
        for (i, item) in c.results.iter().enumerate() {
            let r = up(item.r, off);
            if !cv.visible(r.0, r.1, r.2, r.3) {
                continue;
            }
            data::row_hover(cv, r, self.fx.get(Hit::Result(i as u16)));
            if i + 1 < n {
                editorial::hairline(cv, PAD + 4.0, r.1 + r.3 - 0.5, self.w - 2.0 * PAD - 8.0);
            }
            let right = self.w - PAD - 6.0;
            let tx = self.text.draw_right(cv, &item.time, right, (r.1 + r.3 / 2.0 + 6.0).round(), 16.0, Weight::Medium, fg);
            editorial::two_lines(cv, &mut self.text, PAD + 6.0, r.1, r.3, &item.place.name, &item.sub, fg, tx - 12.0 - (PAD + 6.0));
        }
    }

    // ---------- Input ----------

    /// Marks a part of the page (in content coordinates) for repainting.
    fn mark_page(&mut self, cx: &mut Cx<Self>, r: R) {
        let off = self.offset();
        cx.mark_area(self.id, inflate(up(r, off), 3.0));
    }

    fn with_form<T>(&mut self, f: impl FnOnce(&mut Form) -> T) -> Option<T> {
        match &mut self.page {
            Some(Page::Alarm(form)) | Some(Page::Timer(form)) => Some(f(form)),
            _ => None,
        }
    }

    pub fn spin_wheel(&mut self, cx: &mut Cx<Self>, i: u8, dy: f32) {
        let changed = self.with_form(|f| {
            f.wheel += dy;
            let mut steps = 0;
            while f.wheel.abs() >= WHEEL_STEP {
                steps += if f.wheel < 0.0 { 1 } else { -1 };
                f.wheel -= WHEEL_STEP * f.wheel.signum();
            }
            if steps != 0 {
                if let Some(s) = f.spins.get_mut(i as usize) {
                    s.step(steps);
                }
            }
            (steps != 0).then(|| f.spin_r[i as usize])
        });
        if let Some(Some(r)) = changed {
            self.mark_page(cx, r);
        }
    }

    /// A press on nothing: the fields lose the focus.
    pub fn blur(&mut self, cx: &mut Cx<Self>) {
        if self.with_form(|f| {
            let had = f.focus != Focus::None;
            f.set_focus(Focus::None);
            had
        }) == Some(true)
        {
            cx.mark_area(self.id, self.body());
        }
    }

    pub fn press_page(&mut self, cx: &mut Cx<Self>, hit: Hit) {
        if let Some(Page::City(_)) = &self.page {
            match hit {
                Hit::Result(i) => self.add_city(cx, i as usize),
                Hit::Search => {
                    let x = self.pointer_x();
                    if let Some(Page::City(c)) = &mut self.page {
                        c.field.click(&self.text, c.field_r, x, FIELD_TEXT);
                        cx.mark_area(self.id, c.field_r);
                    }
                }
                _ => {}
            }
            return;
        }
        match hit {
            Hit::Cancel => {
                self.page = None;
                self.relayout(cx);
            }
            Hit::Save => self.save_form(cx),
            Hit::SavePreset => self.save_preset(cx),
            Hit::Delete => {
                self.ask_delete();
                cx.mark(self.id);
            }
            Hit::Preview => {
                if let Some(s) = self.with_form(|f| SOUNDS[f.sound]) {
                    self.ringer.preview(s);
                }
            }
            Hit::SoundMenu | Hit::SnoozeMenu => {
                let snooze = hit == Hit::SnoozeMenu;
                let off = self.offset();
                let made = self.with_form(|f| {
                    let item = |i: usize, label: &str, on: bool| menu::Entry::Item(menu::Item { id: i as u32, label: label.into(), checked: on, ..Default::default() });
                    let list: Vec<_> = if snooze {
                        f.snooze_labels.iter().enumerate().map(|(i, l)| item(i, l, i == f.snooze)).collect()
                    } else {
                        SOUNDS.iter().enumerate().map(|(i, s)| item(i, i18n::tn("plugin.clock.sound", s), i == f.sound)).collect()
                    };
                    (list, up(if snooze { f.snooze_r } else { f.sound_r }, off))
                });
                if let Some((list, r)) = made {
                    self.menu = Some((menu::ContextMenu::open(&self.text, list, r, (self.w, self.h)), snooze));
                    cx.mark(self.id);
                }
            }
            Hit::Label => {
                let x = self.pointer_x();
                let text = &self.text;
                let r = match &mut self.page {
                    Some(Page::Alarm(f)) | Some(Page::Timer(f)) => {
                        f.set_focus(Focus::Label);
                        let r = f.label_r;
                        let off = self.page_scroll.offset();
                        f.label.click(text, up(r, off), x, FIELD_TEXT);
                        Some(r)
                    }
                    _ => None,
                };
                if r.is_some() {
                    cx.mark_area(self.id, self.body());
                }
            }
            _ => {
                self.with_form(|f| match hit {
                    Hit::SpinUp(i) | Hit::SpinDown(i) | Hit::SpinValue(i) => {
                        if f.focus != Focus::Spin(i) {
                            f.set_focus(Focus::Spin(i));
                        }
                        if let Some(s) = f.spins.get_mut(i as usize) {
                            match hit {
                                Hit::SpinUp(_) => s.step(1),
                                Hit::SpinDown(_) => s.step(-1),
                                _ => {}
                            }
                        }
                    }
                    Hit::Day(i) => f.days ^= 1 << i,
                    Hit::Sound(i) => f.sound = i as usize,
                    Hit::Snooze(i) => f.snooze = i as usize,
                    _ => {}
                });
                cx.mark_area(self.id, self.body());
            }
        }
    }

    fn pointer_x(&self) -> f32 {
        self.pointer.0
    }

    fn ask_delete(&mut self) {
        let Some(Page::Alarm(f)) = &self.page else { return };
        let Some(a) = &f.editing else { return };
        let mut time = String::new();
        model::clock_label(&mut time, a.hour, a.minute);
        let msg = i18n::tf("plugin.clock.confirm.deleteAlarm", &[("time", &time)]);
        let mut c = dialog::Confirm::new(msg, i18n::t("plugin.clock.action.delete"), i18n::t("plugin.clock.action.cancel"), true);
        c.layout(&self.text, self.w, self.h);
        self.confirm = Some((c, a.id.clone()));
        self.fx.reset();
    }

    fn save_form(&mut self, cx: &mut Cx<Self>) {
        let Some(page) = self.page.take() else { return };
        match page {
            Page::Alarm(f) => {
                let patch = AlarmPatch {
                    hour: Some(f.spins[0].value),
                    minute: Some(f.spins[1].value),
                    days: Some(f.days),
                    label: Some(f.label.text().trim().to_string()),
                    sound: Some(SOUNDS[f.sound].to_string()),
                    snooze_min: Some(SNOOZE_CHOICES[f.snooze]),
                    enabled: Some(true),
                    cancel_snooze: false,
                };
                let now = chrono::Local::now();
                let saved = match &f.editing {
                    Some(a) => store::update_alarm(&self.db, USER, &a.id, patch, &now),
                    None => store::create_alarm(&self.db, USER, patch, &now),
                };
                match saved {
                    Ok(a) => {
                        if let Some(at) = a.next_at {
                            let when = crate::until_label(at - store::now_ms());
                            self.toast.show(i18n::tf("plugin.clock.toast.alarmSet", &[("when", &when)]), false);
                        }
                    }
                    Err(e) => self.failed(e),
                }
            }
            Page::Timer(f) => {
                let ms = f.duration_ms();
                if ms < 1000 {
                    self.toast.show(i18n::t("plugin.clock.toast.durationRequired").to_string(), true);
                    self.page = Some(Page::Timer(f));
                    self.relayout(cx);
                    return;
                }
                if let Err(e) = store::create_timer(&self.db, USER, f.label.text(), ms, Some(SOUNDS[f.sound]), store::now_ms()) {
                    self.failed(e);
                }
            }
            p => self.page = Some(p),
        }
        self.reload();
        self.relayout(cx);
    }

    fn save_preset(&mut self, cx: &mut Cx<Self>) {
        let Some((ms, label)) = self.with_form(|f| (f.duration_ms(), f.label.text().trim().to_string())) else { return };
        if ms < 1000 {
            self.toast.show(i18n::t("plugin.clock.toast.durationRequired").to_string(), true);
        } else {
            match store::create_preset(&self.db, USER, &label, ms, store::now_ms()) {
                Ok(p) => {
                    // Saved by the user, so it goes among the pinned ones.
                    let name = if label.is_empty() { model::span(ms) } else { format!("{label} {}", model::span(ms)) };
                    if let Some(id) = p["id"].as_str() {
                        self.tags.pins.toggle(&lite_ui::pinned::Tag::new(format!("preset:{id}"), name, "ui/star"));
                        self.tags.pins.save();
                    }
                    self.toast.show(i18n::t("plugin.clock.toast.presetSaved").to_string(), false)
                }
                Err(e) => self.failed(e),
            }
            self.reload();
        }
        self.relayout(cx);
    }

    fn add_city(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some(Page::City(c)) = &self.page else { return };
        let Some(place) = c.results.get(i).map(|r| r.place.clone()) else { return };
        if let Err(e) = store::add_city(&self.db, USER, &place, store::now_ms()) {
            self.failed(e);
        }
        self.page = None;
        self.reload();
        self.relayout(cx);
    }

    /// Runs the city search for the field's text.
    fn search(&mut self) {
        let Some(Page::City(c)) = &mut self.page else { return };
        let now = chrono::Utc::now();
        c.results = cities::search(c.field.text(), 20)
            .into_iter()
            .map(|place| {
                let (sub, time) = match place.zone() {
                    Some(tz) => {
                        use chrono::Timelike;
                        let local = now.with_timezone(&tz);
                        let mut time = String::new();
                        model::clock_label(&mut time, local.hour(), local.minute());
                        let offset = lite_clock_core::time::offset_label(model::zone_offset(tz, now));
                        let sub = if place.country.is_empty() { format!("UTC{offset}") } else { format!("{} · UTC{offset}", place.country) };
                        (sub, time)
                    }
                    None => (place.country.clone(), String::new()),
                };
                ResultItem { place, sub, time, r: ZERO }
            })
            .collect();
    }

    pub fn page_key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if k.code == keys::code::ESC {
            self.page = None;
            self.relayout(cx);
            return;
        }
        if let Some(Page::City(c)) = &mut self.page {
            match c.field.key(k) {
                FieldEvent::Changed => {
                    self.search();
                    self.page_scroll.reset();
                    self.relayout(cx);
                }
                FieldEvent::Moved => cx.mark_area(self.id, c.field_r),
                FieldEvent::Submit => self.add_city(cx, 0),
                FieldEvent::Ignored => {}
            }
            return;
        }
        if k.code == keys::code::TAB {
            self.with_form(|f| {
                let next = f.next_focus(k.shift);
                f.set_focus(next);
            });
            cx.mark_area(self.id, self.body());
            return;
        }
        let focus = self.with_form(|f| f.focus).unwrap_or(Focus::None);
        match focus {
            Focus::Label => {
                let ev = self.with_form(|f| (f.label.key(k), f.label_r));
                match ev {
                    Some((FieldEvent::Submit, _)) => self.save_form(cx),
                    Some((FieldEvent::Changed | FieldEvent::Moved, r)) => self.mark_page(cx, r),
                    _ => {}
                }
            }
            _ if k.code == keys::code::ENTER => self.save_form(cx),
            Focus::Spin(i) => {
                if let Some(Some(r)) = self.with_form(|f| f.spins.get_mut(i as usize).is_some_and(|s| s.key(&k)).then(|| f.spin_r[i as usize])) {
                    self.mark_page(cx, r);
                }
            }
            Focus::None => {
                // Typing a digit starts with the first number.
                if matches!(k.ch, Some('0'..='9')) {
                    self.with_form(|f| {
                        f.set_focus(Focus::Spin(0));
                        f.spins[0].key(&k);
                    });
                    cx.mark_area(self.id, self.body());
                }
            }
        }
    }
}
