//! The head of Alarms and World: the time over the user's wallpaper, when the sun sets
//! or rises, the date and the next alarm. Timer has the stopwatch there.

use chrono::{Datelike, Timelike};
use lite_clock_core::cities;
use lite_clock_core::store;
use lite_core::wallpaper;
use lite_ui::head::{Content, HeadAction, Kind};
use lite_ui::tiny_skia::Pixmap;
use lite_ui::{i18n, Canvas};

use crate::{model, Clock, Hit, TIMERS};

/// The texts of the head, made once a minute.
#[derive(Default)]
pub struct Face {
    pub time: String,
    /// "Sunset at 16:41"; with the city when it is only the zone's.
    pub sun: String,
    /// "Wednesday 23 December · next alarm in 14 h 49 min".
    pub line: String,
    /// The number of the user's wallpaper.
    pub picture: usize,
    /// The place of the computer's time zone, looked for once (`None`: not yet).
    zone: Option<Option<cities::Place>>,
}

/// The name of the computer's time zone.
fn zone_name() -> Option<String> {
    let named = std::env::var("TZ").ok().filter(|t| t.contains('/')).map(|t| t.trim_start_matches(':').to_string());
    named.or_else(|| Some(std::fs::read_link("/etc/localtime").ok()?.to_str()?.split_once("zoneinfo/")?.1.to_string()))
}

/// Part `n` of a list of names.
fn pick(key: &'static str, n: u32) -> &'static str {
    i18n::t(key).split(',').nth(n as usize).unwrap_or("").trim()
}

/// `s` with a capital first.
pub fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

/// The wallpaper, large enough for a head.
fn picture(which: usize) -> Option<Pixmap> {
    if wallpaper::is_picture(which) {
        if let Ok(p) = Pixmap::load_png(wallpaper::picture_file(which)) {
            return Some(p);
        }
    }
    let mut pm = Pixmap::new(960, 600)?;
    wallpaper::paint(&mut pm, which, false);
    Some(pm)
}

impl Clock {
    /// The head's texts for this minute.
    pub fn refresh_face(&mut self) {
        let now = chrono::Local::now();
        let ms = store::now_ms();
        self.face.time.clear();
        model::clock_label(&mut self.face.time, now.hour(), now.minute());
        let (day, month) = (pick("lite.clock.weekdays", now.weekday().num_days_from_monday()), pick("lite.clock.months", now.month0()));
        self.face.line = capital(&i18n::tf("lite.clock.date", &[("weekday", day), ("day", &now.day().to_string()), ("month", month)]));
        if let Some(at) = self.alarms.iter().filter_map(|i| i.a.snoozed_until.or(i.a.next_at.filter(|_| i.a.enabled))).min() {
            self.face.line.push_str(" · ");
            self.face.line.push_str(&i18n::tf("lite.clock.next", &[("when", &crate::until_label(at - ms))]));
        }
        self.face.sun = self.sun_line(now.to_utc());
        self.face.picture = lite_core::settings::Settings::load().wallpaper;
    }

    /// When the sun sets or rises next where the user is: at their first city of the world
    /// clock in the computer's own time zone, or in the zone's city, which is then named.
    fn sun_line(&mut self, now: chrono::DateTime<chrono::Utc>) -> String {
        let zone = zone_name().unwrap_or_default();
        let mine = self.cities.iter().map(|c| &c.c.place).find(|p| p.tz == zone && p.lat.is_some());
        let (place, named) = match mine {
            Some(p) => (Some(p), false),
            None => (self.face.zone.get_or_insert_with(|| cities::of_zone(&zone)).as_ref(), true),
        };
        let Some(p) = place else { return String::new() };
        let (Some(lat), Some(lon)) = (p.lat, p.lon) else { return String::new() };
        let Some((rises, at)) = cities::next_sun(lat, lon, now) else { return String::new() };
        let key = if rises { "lite.clock.sunrise" } else { "lite.clock.sunset" };
        let line = i18n::tf(key, &[("time", &crate::local_hm(at.timestamp_millis()))]);
        if named { format!("{line} · {}", p.name) } else { line }
    }

    pub fn layout_head(&mut self) {
        if self.tab != TIMERS {
            let kind = if self.backs.is_some() { Kind::Full } else { Kind::Plain };
            let f = &self.face;
            self.head.layout(&self.text, self.w, &Content { kind, eyebrow: &f.sun, figure: (&f.time, ""), sub: &f.line, ..Content::default() });
            return;
        }
        let sw = &self.sw.sw;
        let (running, begun) = (sw.running(), sw.running() || sw.elapsed(store::now_ms()) > 0);
        let (icon, key) = if running {
            ("ui/pause", "plugin.clock.stopwatch.pause")
        } else if begun {
            ("ui/play", "plugin.clock.stopwatch.resume")
        } else {
            ("ui/play", "plugin.clock.stopwatch.start")
        };
        let mut actions = vec![HeadAction::Key(icon, i18n::t(key).into())];
        // Nothing to reset before it began.
        if begun {
            let (icon, key) = if running { ("ui/list-ordered", "plugin.clock.stopwatch.lap") } else { ("ui/refresh", "plugin.clock.stopwatch.reset") };
            actions.push(HeadAction::Round(icon, i18n::t(key).into(), false));
        }
        let eyebrow = i18n::t("plugin.clock.view.stopwatch");
        self.head.layout(&self.text, self.w, &Content { kind: Kind::Plain, eyebrow, figure: (&self.sw.display, ""), actions, min_height: 280.0, ..Content::default() });
        for (r, hit) in self.head.actions.iter().zip([Hit::SwMain, Hit::SwSecondary]) {
            self.hits.push((*r, hit, true));
        }
    }

    pub fn paint_head(&mut self, cv: &mut Canvas, off: f32) {
        let made = match &mut self.backs {
            Some(b) if self.tab != TIMERS => {
                let which = self.face.picture;
                b.head(0, &format!("wallpaper {which}"), &self.head.spec(cv.scale()), move || Box::new(move || picture(which)))
            }
            _ => None,
        };
        let fx = &self.fx;
        self.head.paint(cv, &mut self.text, -off, made.as_deref(), |i| fx.get(if i == 0 { Hit::SwMain } else { Hit::SwSecondary }));
    }
}
