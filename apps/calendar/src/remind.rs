//! Reminders without a notification daemon (Lite has none yet).
//!
//! The core decides what fires and when ([`reminders::scan`],
//! [`reminders::take_due`]); here the app plans its next wake-up from
//! [`reminders::next_fire`] and, at that time, shows each due reminder as a
//! card of its own surface: a layer at the top right of the screen, over the
//! windows and under the bar, as LiteAura's notification banners (`hud.js`).
//! A card says when the event starts ("Starting now", "In 10 min"), its title,
//! time and place, and has Open (the event in the window) and a close cross.
//! Cards stay until closed.
//!
//! The process stays, without a window, while a reminder is ahead (as Clock
//! does for its alarms); when it is not running, the desktop widget's process
//! starts it at the due time with `remind` ([`crate::widget`]).

use std::time::{Duration, Instant};

use chrono::{Local, NaiveDate, TimeZone};
use serde_json::Value;

use lite_calendar_core::reminders;
use lite_compat::Db;
use lite_ui::app::{Anchor, Cx, Id, KeyboardInteractivity, Layer, LayerSpec, Pointer, BTN_LEFT};
use lite_ui::button::{self, Button, ButtonKind};
use lite_ui::{i18n, inside, theme, widgets, Canvas, Text, Weight, R};

use crate::{icons, model, Cal, USER};

/// How far ahead the next reminder is looked for (the longest lead is four
/// weeks; a later one is found on a later plan).
const HORIZON_DAYS: i64 = 35;
/// Planned again at least this often (new days come into the horizon).
const REPLAN: Duration = Duration::from_secs(6 * 3600);
const MAX_CARDS: usize = 3;
const CARD_W: f32 = 320.0;
const CARD_H: f32 = 112.0;
const GAP: f32 = 8.0;
const MARGIN: f32 = widgets::CARD_MARGIN;

/// One reminder on screen.
struct Card {
    event_id: String,
    date: Option<NaiveDate>,
    title: String,
    body: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Part {
    Open(usize),
    Close(usize),
}

#[derive(Default)]
pub struct Reminders {
    /// The next fire time (a UTC timestamp) and when to wake for it.
    next: Option<i64>,
    wake: Option<Instant>,
    cards: Vec<Card>,
    surface: Option<Id>,
    size: (f32, f32),
    text: Option<Text>,
    hover: Option<Part>,
    /// "CALENDAR", the cards' head.
    label: String,
}

/// Minutes from now to the event's start (`None` for an all-day event).
fn starts_in(r: &Value) -> Option<i64> {
    if r["all_day"].as_bool() == Some(true) {
        return None;
    }
    let date = model::parse_date(r["date"].as_str()?)?;
    let m = model::minutes_of(r["start_time"].as_str()?)?;
    let start = Local.from_local_datetime(&date.and_hms_opt((m / 60) as u32, (m % 60) as u32, 0)?).earliest()?;
    Some(((start.timestamp() - Local::now().timestamp()) as f64 / 60.0).round() as i64)
}

/// The card's title (LiteAura's `titleFor`).
fn title_for(r: &Value) -> String {
    match starts_in(r) {
        None if r["minutes"].as_i64() == Some(0) => i18n::t("plugin.calendar.notify.today").to_string(),
        None => i18n::t("plugin.calendar.notify.upcoming").to_string(),
        Some(m) if m <= 0 => i18n::t("plugin.calendar.notify.now").to_string(),
        Some(m) if m <= 60 => i18n::tf("plugin.calendar.notify.soon", &[("minutes", &m.to_string())]),
        Some(_) => i18n::t("plugin.calendar.notify.upcoming").to_string(),
    }
}

/// The card's line (LiteAura's `bodyFor`): title · time · place.
fn body_for(r: &Value) -> String {
    let s = |k: &str| r[k].as_str().unwrap_or("").to_string();
    let mut parts = vec![s("title")];
    let (date, time) = (s("date"), s("start_time"));
    if r["all_day"].as_bool() == Some(true) || time.is_empty() {
        parts.push(date);
    } else if model::parse_date(&date) == Some(Local::now().date_naive()) {
        parts.push(time);
    } else {
        parts.push(format!("{date} {time}"));
    }
    let loc = s("location");
    if !loc.is_empty() {
        parts.push(loc);
    }
    parts.join(" · ")
}

impl Reminders {
    /// Looks for the next reminder and sets the wake-up.
    pub fn plan(&mut self, db: &Db) {
        let now = chrono::Utc::now().timestamp();
        self.next = reminders::next_fire(db, now, HORIZON_DAYS).unwrap_or_else(|e| {
            eprintln!("{}: reminders: {e}", crate::APP);
            None
        });
        let until = self.next.map(|t| Duration::from_secs((t - now).max(0) as u64)).unwrap_or(REPLAN).min(REPLAN);
        self.wake = Some(Instant::now() + until + Duration::from_millis(500));
    }

    /// Whether a reminder is ahead: the process waits for it without a window.
    pub fn keeps_running(&self) -> bool {
        self.next.is_some()
    }

    /// Whether a card is on screen.
    pub fn showing(&self) -> bool {
        !self.cards.is_empty()
    }

    pub fn wake(&self) -> Option<Instant> {
        if self.next.is_some() || self.surface.is_some() {
            self.wake
        } else {
            None
        }
    }

    pub fn tick(&mut self, cx: &mut Cx<Cal>, db: &Db) {
        if self.wake.is_some_and(|w| Instant::now() >= w) {
            self.fire(cx, db);
            self.plan(db);
        }
    }

    /// Shows the reminders due now.
    pub fn fire(&mut self, cx: &mut Cx<Cal>, db: &Db) {
        let due = match reminders::take_due(db, USER) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("{}: reminders: {e}", crate::APP);
                return;
            }
        };
        if due.is_empty() {
            return;
        }
        for r in &due {
            self.cards.push(Card {
                event_id: r["event_id"].as_str().unwrap_or("").to_string(),
                date: r["date"].as_str().and_then(model::parse_date),
                title: title_for(r),
                body: body_for(r),
            });
        }
        let extra = self.cards.len().saturating_sub(MAX_CARDS);
        self.cards.drain(..extra);
        self.show(cx);
    }

    fn surface_size(&self) -> (u32, u32) {
        let n = self.cards.len() as f32;
        ((CARD_W + 2.0 * MARGIN) as u32, (n * CARD_H + (n - 1.0).max(0.0) * GAP + 2.0 * MARGIN) as u32)
    }

    /// Makes the surface fit the cards (a new one when their number changed).
    fn show(&mut self, cx: &mut Cx<Cal>) {
        if let Some(id) = self.surface.take() {
            cx.destroy(id);
        }
        self.label = i18n::t("plugin.calendar.app").to_string();
        if self.cards.is_empty() {
            self.text = None;
            self.hover = None;
            return;
        }
        self.text.get_or_insert_with(Text::new);
        let spec = LayerSpec {
            layer: Layer::Top,
            namespace: "lite-calendar-reminder",
            anchor: Anchor::Top | Anchor::Right,
            size: self.surface_size(),
            exclusive: 0,
            margin: (4, 4, 0, 0),
            keyboard: KeyboardInteractivity::None,
        };
        self.size = (0.0, 0.0);
        self.surface = Some(cx.create(spec));
    }

    pub fn configured(&mut self, cx: &mut Cx<Cal>, id: Id, w: u32, h: u32) {
        if Some(id) == self.surface {
            self.size = (w as f32, h as f32);
            cx.mark(id);
        }
    }

    pub fn closed(&mut self, id: Id) {
        if Some(id) == self.surface {
            self.surface = None;
            self.cards.clear();
            self.text = None;
        }
    }

    fn card_rect(&self, i: usize) -> R {
        (MARGIN, MARGIN + i as f32 * (CARD_H + GAP), CARD_W, CARD_H)
    }

    fn open_rect(&self, i: usize, text: &Text) -> R {
        let c = self.card_rect(i);
        let w = open_button().width(text);
        (c.0 + c.2 - 14.0 - w, c.1 + c.3 - 14.0 - 30.0, w, 30.0)
    }

    fn close_rect(&self, i: usize) -> R {
        let c = self.card_rect(i);
        (c.0 + c.2 - 8.0 - 28.0, c.1 + 8.0, 28.0, 28.0)
    }

    fn part_at(&self, x: f32, y: f32) -> Option<Part> {
        let text = self.text.as_ref()?;
        (0..self.cards.len()).find_map(|i| {
            if inside(self.close_rect(i), x, y) {
                Some(Part::Close(i))
            } else if inside(self.open_rect(i, text), x, y) || inside(self.card_rect(i), x, y) {
                Some(Part::Open(i))
            } else {
                None
            }
        })
    }

    pub fn paint(&mut self, id: Id, cv: &mut Canvas) {
        if Some(id) != self.surface || self.size.0 <= 0.0 {
            return;
        }
        let Some(mut text) = self.text.take() else { return };
        let th = theme::current();
        let fg = th.color("palette.text");
        let muted = th.color("palette.muted");
        let panel = th.color("palette.panel");
        for (i, card) in self.cards.iter().enumerate() {
            let r = self.card_rect(i);
            widgets::card(cv, r, th.num("style.radius"), panel);
            icons::calendar(cv, r.0 + 22.0, r.1 + 22.0, 14.0, muted);
            text.draw(cv, &self.label, r.0 + 36.0, r.1 + 26.5, 12.5, Weight::Regular, muted);
            let c = self.close_rect(i);
            let hv = if self.hover == Some(Part::Close(i)) { 1.0 } else { 0.0 };
            button::tool_button(cv, c.0 + 14.0, c.1 + 14.0, 28.0, icons::close, muted, hv);
            text.draw_fit(cv, &card.title, r.0 + 16.0, r.1 + 54.0, 14.5, Weight::Medium, fg, r.2 - 32.0);
            text.draw_fit(cv, &card.body, r.0 + 16.0, r.1 + 74.0, 13.0, Weight::Regular, muted, r.2 - 32.0);
            let o = self.open_rect(i, &text);
            let hv = if self.hover == Some(Part::Open(i)) { 1.0 } else { 0.0 };
            open_button().paint(cv, &mut text, o, hv);
        }
        self.text = Some(text);
    }

    /// A pointer event on the cards' surface; returns the event to open.
    pub fn pointer(&mut self, cx: &mut Cx<Cal>, id: Id, ev: Pointer) -> Option<(String, Option<NaiveDate>)> {
        if Some(id) != self.surface {
            return None;
        }
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                let h = self.part_at(x, y);
                if h != self.hover {
                    self.hover = h;
                    cx.mark(id);
                }
                None
            }
            Pointer::Leave => {
                self.hover = None;
                cx.mark(id);
                None
            }
            Pointer::Release { button: BTN_LEFT, x, y } => {
                let part = self.part_at(x, y)?;
                let (i, open) = match part {
                    Part::Open(i) => (i, true),
                    Part::Close(i) => (i, false),
                };
                let card = self.cards.remove(i);
                self.hover = None;
                self.show(cx);
                open.then_some((card.event_id, card.date))
            }
            _ => None,
        }
    }
}

fn open_button() -> Button<'static> {
    Button::new(i18n::t("plugin.calendar.notify.open"), ButtonKind::Secondary).size(13.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn card_texts_follow_liteaura() {
        let all_day = json!({"title": "Holiday", "date": "2026-12-24", "all_day": true, "minutes": 0, "location": ""});
        assert_eq!(starts_in(&all_day), None);
        assert_eq!(body_for(&all_day), "Holiday · 2026-12-24");
        let later = json!({"title": "Call", "date": "2099-01-02", "start_time": "10:00", "all_day": false, "location": "Room 4"});
        assert_eq!(body_for(&later), "Call · 2099-01-02 10:00 · Room 4");
        assert!(starts_in(&later).unwrap() > 60);
    }
}
