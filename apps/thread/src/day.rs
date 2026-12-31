//! What the first screen shows: the four parts of the day, each a board of the user's own
//! things with a scene of light for what each one is, and the things that stand on the
//! thread between them. Only sentences and places are made here; [`crate::light`] draws.

use std::collections::HashSet;

use chrono::{Datelike, Duration, Local, NaiveDate, TimeZone, Timelike};
use lite_sys::media::Track;
use lite_sys::power::Battery;
use lite_sys::weather::{self, Weather};
use lite_thread_core::lay::Wish;
use lite_thread_core::moment::{bounds, day_of, local};
use lite_thread_core::sources::{Film, Sources, Waiting};
use lite_thread_core::{Moment, Open, When};
use lite_ui::i18n::{t, tf, tp};
use lite_ui::scene::Scene;

use crate::rows;

pub const BLUE: u32 = 0x7aa9ff;
pub const PINK: u32 = 0xff7eb0;
pub const GREEN: u32 = 0x74e39a;
pub const AMBER: u32 = 0xffc057;
pub const ORANGE: u32 = 0xff8a66;
pub const SKY: u32 = 0x69c4ff;
pub const VIOLET: u32 = 0xc99bff;

/// A part of the day begins at these hours, the night at the last one.
const PARTS: [u32; 4] = [5, 12, 18, 22];
/// The most widgets of a board.
const MOST: usize = 8;
/// How long a thing that was set aside can be taken back, in seconds.
pub const BACK: i64 = 5;

/// What was read from the apps' files, away from the window.
#[derive(Clone, Debug, Default)]
pub struct Raw {
    /// From yesterday to two weeks from now, oldest first.
    pub rows: Vec<Moment>,
    pub film: Option<Film>,
    pub alarm: Option<(i64, String)>,
    pub timer: Option<(i64, i64, String)>,
    /// The note changed last today, whole.
    pub note: Option<(Moment, String)>,
    pub week: [f32; 7],
    /// Photos of this day in the years before.
    pub ago: Vec<Moment>,
    pub weather: Option<Weather>,
    /// What waits for an answer.
    pub waits: Vec<Waiting>,
    /// Those that need none, as they were kept.
    pub sure: Vec<String>,
}

impl Raw {
    pub fn read(s: &Sources, rows: Vec<Moment>, now: i64) -> Raw {
        let today = day_of(now);
        // The last one with something written on it.
        let note = rows.iter().rev().filter(|m| m.app == "notes" && m.at >= start(now)).take(8).find_map(|m| Some((m.clone(), s.note(m.id.strip_prefix("notes:")?)?)).filter(|n| n.1.trim().len() > 60));
        let ago = (1..=6).filter_map(|y| today.with_year(today.year() - y)).map(|d| (local(d, ""), local(d + Duration::days(1), ""))).map(|(a, b)| s.between(None, a, b, now).into_iter().filter(|m| m.app == "photos").collect::<Vec<_>>()).find(|v| !v.is_empty());
        Raw { film: s.film(now), alarm: s.alarm(now), timer: s.timer(now), note, week: s.week(today - Duration::days(i64::from(today.weekday().num_days_from_monday())), now), ago: ago.unwrap_or_default(), weather: weather::load(), waits: s.waiting(now), sure: Vec::new(), rows }
    }
}

/// What is true at this instant.
#[derive(Clone, Debug, Default)]
pub struct Live {
    pub track: Option<Track>,
    /// Where the song is, in seconds, and since when.
    pub song: Option<(f64, i64)>,
    pub battery: Option<Battery>,
    /// The timer of a board: when it ends.
    pub timer: Option<i64>,
    /// What needs no answer, and what was set aside just now, with the time.
    pub sure: HashSet<String>,
    pub just: Option<(String, i64)>,
}

/// The number a scene turns into under the pointer.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Number {
    #[default]
    None,
    Word(String),
    /// The time there is until then, and since then.
    Until(i64),
    Since(i64),
}

impl Number {
    pub fn text(&self, now: i64) -> String {
        match self {
            Number::None => String::new(),
            Number::Word(s) => s.clone(),
            Number::Until(t) => crate::cards::clock((t - now).max(0) as f64),
            Number::Since(t) => crate::cards::clock((now - t).max(0) as f64),
        }
    }
}

/// How a widget looks.
#[derive(Clone, Debug, PartialEq)]
pub enum Face {
    /// In dots; words at its foot, and beside it where it is wide.
    Dots { foot: String, side: String },
    /// Words, with its light at the foot on the right.
    Card(Says),
    /// Things in a list: what a touch ticks, whether it is done, what it says.
    List { rows: Vec<(String, bool, String)>, count: String },
    Picture { file: String, sub: String },
    /// A sheet: what is written on it.
    Paper(String),
    Words(String),
}

/// What a widget says before it is touched.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Says {
    /// A figure over its name.
    pub head: String,
    pub sub: String,
    /// It is somebody's own words.
    pub quote: bool,
    /// At its foot.
    pub note: String,
    /// Hours and what is at them.
    pub lines: Vec<(String, String)>,
    /// Days, one beside the other.
    pub days: Vec<(String, String)>,
}

/// What can be done with a thing on its widget.
#[derive(Clone, Debug, PartialEq)]
pub enum Do {
    Open(Open),
    Play(String),
    /// It is fine as it is: it asks no more, or again.
    Sure(String, bool),
}

/// What is said and done of a thing from near, when it has the board.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Near {
    pub rows: Vec<(String, String)>,
    /// The first ones, so many, are on the small widget too.
    pub acts: Vec<(String, Do)>,
    pub quick: usize,
}

/// One thing of the day.
#[derive(Clone, Debug, PartialEq)]
pub struct Thing {
    pub key: String,
    pub scene: Scene,
    pub number: Number,
    /// It is happening: it moves by itself.
    pub live: bool,
    pub name: String,
    /// Beside its name, in the row under the hour and on the thread.
    pub value: String,
    /// When it is looked at alone.
    pub big: String,
    pub line: String,
    pub color: u32,
    pub filled: bool,
    pub face: Face,
    pub open: Open,
    pub wish: Wish,
    pub near: Near,
    /// It waits for a decision: its light has no shape yet.
    pub waits: bool,
}

impl Thing {
    /// It has a scene of its own.
    pub fn dots(&self) -> bool {
        matches!(self.face, Face::Dots { .. } | Face::Card(_))
    }

    /// How wide it is among those of its row.
    pub fn wide(&self) -> f32 {
        match self.wish.want.0 {
            0 | 1 => 1.0,
            _ => 1.5,
        }
    }

    fn says(mut self, s: Says) -> Thing {
        self.face = Face::Card(s);
        self
    }

    fn act(mut self, name: &'static str, what: Do) -> Thing {
        self.near.acts.push((t(name).into(), what));
        self
    }

    fn row(mut self, name: &'static str, says: impl Into<String>) -> Thing {
        let says = says.into();
        if !says.is_empty() {
            self.near.rows.push((t(name).into(), says));
        }
        self
    }

    /// What it opens is one of the things to do.
    fn opens(self, name: &'static str) -> Thing {
        let what = Do::Open(self.open.clone());
        if self.open == Open::Nothing { self } else { self.act(name, what) }
    }
}

/// A part of the day.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Part {
    pub name: String,
    pub hour: String,
    pub hello: String,
    pub date: String,
    pub line: String,
    pub color: u32,
    pub now: bool,
    pub things: Vec<Thing>,
}

/// A thing on the thread, `at` parts of the day from the first one.
#[derive(Clone, Debug, PartialEq)]
pub struct Clump {
    pub at: f32,
    pub thing: Thing,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Day {
    pub parts: Vec<Part>,
    pub clumps: Vec<Clump>,
}

/// When the day of `now` began: until five in the morning it is still the one before.
fn start(now: i64) -> i64 {
    let t = Local.timestamp_opt(now, 0).single().unwrap_or_default();
    let d = if t.hour() < PARTS[0] { t.date_naive() - Duration::days(1) } else { t.date_naive() };
    local(d, "05:00")
}

/// Which part of its day `now` is in.
pub fn part_of(now: i64) -> usize {
    let h = Local.timestamp_opt(now, 0).single().map_or(12, |t| t.hour());
    if h < PARTS[0] { 3 } else { PARTS.iter().rposition(|p| h >= *p).unwrap_or(0) }
}

fn starts(now: i64) -> [i64; 5] {
    let d = day_of(start(now));
    let at = |h: u32| local(d, &format!("{h:02}:00"));
    [at(PARTS[0]), at(PARTS[1]), at(PARTS[2]), at(PARTS[3]), local(d + Duration::days(1), "05:00")]
}

/// "16:20", with nothing before a single figure.
pub fn hour(at: i64) -> String {
    unpadded(&rows::clock(at))
}

/// "07:00" is "7:00", and midnight "0:00".
fn unpadded(s: &str) -> String {
    s.strip_prefix('0').unwrap_or(s).to_string()
}

fn wish(want: (usize, usize), most: (usize, usize)) -> Wish {
    Wish { want, most }
}

const ONE: Wish = Wish { want: (1, 1), most: (2, 1) };

fn dots(key: &str, scene: Scene, number: Number, name: &str, value: &str, foot: &str, (big, line): (String, String), color: u32) -> Thing {
    Thing { key: key.into(), scene, number, live: false, name: name.into(), value: value.into(), big, line, color, filled: false, face: Face::Dots { foot: foot.into(), side: String::new() }, open: Open::Nothing, wish: ONE, near: Near::default(), waits: false }
}

fn lite(app: &str, message: &str) -> Open {
    Open::App { app: format!("lite-{app}"), message: message.into() }
}

fn word(s: impl Into<String>) -> Number {
    Number::Word(s.into())
}

/// The scene of the sky.
pub fn sky(code: i64, day: bool, now: i64) -> Scene {
    match code {
        51..=82 | 95..=99 => Scene::Rain,
        _ if day => Scene::Sun,
        _ => Scene::Moon(moon(now)),
    }
}

/// How much of the moon is lit.
pub fn moon(now: i64) -> f32 {
    // From a new moon, 2000-01-06 18:14 UTC.
    let p = ((now - 947_182_440) as f64 / 86_400.0 / 29.530_588_853).rem_euclid(1.0);
    ((1.0 - (p * std::f64::consts::TAU).cos()) / 2.0) as f32
}

fn sky_word(code: i64) -> &'static str {
    t(match code {
        0 | 1 => "lite.thread.light.sky.clear",
        2 => "lite.thread.light.sky.partly",
        45 | 48 => "lite.thread.light.sky.fog",
        51 | 53 | 55 => "lite.thread.light.sky.drizzle",
        61..=67 | 80..=82 => "lite.thread.light.sky.rain",
        71..=77 => "lite.thread.light.sky.snow",
        95..=99 => "lite.thread.light.sky.storm",
        _ => "lite.thread.light.sky.cloudy",
    })
}

/// The forecast from `at` on: what the sky does and when it changes.
fn weather_at(w: &Weather, at: i64, now: i64) -> Option<Thing> {
    let here = Local.timestamp_opt(at, 0).single()?.format("%Y-%m-%dT%H").to_string();
    let is_now = (at - now).abs() < 3600;
    let i = w.hourly.iter().position(|h| h.time.starts_with(&here));
    let h = i.map(|i| &w.hourly[i]);
    if !is_now && h.is_none() {
        return None;
    }
    let (code, temp) = if is_now { (w.code, w.temp) } else { h.map(|h| (h.code, h.temp))? };
    let day = h.map_or(true, |h| h.day);
    let wet = |c: i64| (51..=99).contains(&c);
    // Until when it stays wet or dry.
    let until = i.and_then(|i| w.hourly[i..].iter().take(12).find(|h| wet(h.code) != wet(code))).and_then(|h| h.time.get(11..16)).map(unpadded);
    let foot = match (&until, wet(code)) {
        (Some(u), true) => tf("lite.thread.light.dry-from", &[("time", u)]),
        (Some(u), false) => tf("lite.thread.light.wet-from", &[("time", u)]),
        (None, _) => w.place.clone(),
    };
    let temp = weather::temp_text(temp);
    let name = sky_word(code);
    let date = day_of(at).to_string();
    let ends = w.daily.iter().find(|d| d.date == date).map(|d| tf("lite.thread.light.from-to", &[("min", &weather::temp_text(d.min)), ("max", &weather::temp_text(d.max))]));
    let line = [Some(w.place.clone()), ends].into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(". ");
    let big = if until.is_some() { foot.clone() } else { format!("{name}, {temp}") };
    let mut o = dots("weather", sky(code, day, at), word(&temp), name, &temp, &foot, (big, line), BLUE);
    (o.filled, o.live) = (true, is_now);
    Some(o)
}

/// What an appointment is like, by its words and whether it has a place.
fn event_scene(m: &Moment) -> Scene {
    let has = |k: &str| {
        let s = lite_thread_core::words::split(&format!("{} {}", m.title, m.words));
        t(k).split(',').any(|w| s.iter().any(|o| o == w.trim()))
    };
    if has("lite.thread.light.words.train") {
        Scene::Train
    } else if has("lite.thread.light.words.call") {
        Scene::Call
    } else if !m.sub.is_empty() {
        Scene::Road
    } else {
        Scene::Steps
    }
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

fn event(m: &Moment, now: i64, wide: bool) -> Thing {
    let at = hour(m.at);
    let far = if m.when == When::Now { t("lite.thread.now").to_string() } else { rows::far(m, now) };
    let place = m.sub.clone();
    let big = tf("lite.thread.light.next", &[("what", &m.title), ("time", &at)]);
    let line = [place.clone(), far.clone()].into_iter().filter(|s| !s.is_empty()).map(|s| capital(&s)).collect::<Vec<_>>().join(". ");
    let mut o = dots(&m.id, event_scene(m), word(&at), &m.title, &at, &capital(&far), (big, line), PINK);
    (o.filled, o.open) = (true, m.open.clone());
    if wide {
        o.wish = wish((2, 1), (2, 1));
        o.face = Face::Dots { foot: capital(&far), side: if place.is_empty() { at } else { place } };
    }
    o
}

fn todo(open: &[&Moment], done: usize) -> Option<Thing> {
    let of = open.len() + done;
    if of == 0 {
        return None;
    }
    let left = if open.is_empty() { t("lite.thread.light.done").to_string() } else { tp("lite.thread.light.left", open.len() as i64, &[]) };
    let first = open.iter().take(2).map(|m| m.title.clone()).collect::<Vec<_>>().join(", ");
    let count = format!("{done}/{of}");
    // (Of many, as many lights as there is room for.)
    let part = |n: usize| if of <= 8 { n } else { (n * 8).div_ceil(of) } as u8;
    let mut o = dots("tasks", Scene::Tasks { done: part(done), of: part(of) }, word(&count), t("lite.thread.light.todo"), &count, &left, (left.clone(), first), GREEN);
    o.open = lite("tasks", "show");
    Some(o)
}

fn todo_list(open: &[&Moment], most: usize) -> Thing {
    let o = todo(open, 0).unwrap_or_else(|| dots("tasks", Scene::Empty, Number::None, "", "", "", Default::default(), GREEN));
    let rows = open.iter().take(most).map(|m| (m.id.strip_prefix("tasks:").unwrap_or("").to_string(), false, m.title.clone())).collect();
    Thing { face: Face::List { rows, count: open.len().to_string() }, wish: ONE, ..o }
}

fn mail(all: &[&Moment]) -> Option<Thing> {
    let last = all.last()?;
    let n = all.len() as i64;
    let mut o = dots("mail", Scene::Door, word(n.to_string()), t("lite.thread.light.mail"), &tp("lite.thread.mails", n, &[]), &last.title, (last.title.clone(), last.sub.clone()), ORANGE);
    o.open = if n == 1 { last.open.clone() } else { lite("mail", "show") };
    Some(o)
}

fn mail_list(all: &[&Moment]) -> Option<Thing> {
    let rows = all.iter().rev().take(5).map(|m| (String::new(), false, format!("{}, {}", m.place, m.title))).collect();
    Some(Thing { face: Face::List { rows, count: all.len().to_string() }, wish: wish((1, 2), (2, 2)), ..mail(all)? })
}

/// The photos of a while: the last one, and how many there are.
fn photos(key: &str, name: &str, all: &[&Moment], want: Wish) -> Option<Thing> {
    let last = all.last()?;
    let sub = tp("lite.thread.photos", all.len() as i64, &[]);
    let name = if name.is_empty() { last.place.clone() } else { name.to_string() };
    let mut o = dots(key, Scene::Arriving(Some(1.0)), Number::None, &name, &sub, "", (name.clone(), sub.clone()), SKY);
    (o.face, o.wish, o.open) = (Face::Picture { file: last.picture.clone()?, sub }, want, last.open.clone());
    Some(o)
}

fn music(l: &Live) -> Option<Thing> {
    let tr = l.track.as_ref()?;
    let state = t(if tr.playing { "lite.thread.playing" } else { "lite.thread.paused" });
    let mut o = dots("music", Scene::Music, l.song.filter(|_| tr.playing).map_or(word("♪"), |s| Number::Since(s.1 - s.0 as i64)), state, state, &tr.title, (tr.title.clone(), tr.artist.clone()), VIOLET);
    (o.live, o.open) = (tr.playing, lite("music", "show"));
    Some(o)
}

fn battery(l: &Live) -> Option<Thing> {
    let b = l.battery.as_ref()?;
    let p = format!("{}%", b.percent);
    let time = b.seconds.map(|s| (s as i64).max(60)).map(|s| if s < 5400 { tp("lite.thread.light.minutes", s / 60, &[]) } else { tp("lite.thread.light.hours", (s + 1800) / 3600, &[]) });
    let foot = match (&time, b.charging) {
        (Some(s), true) => tf("lite.thread.light.full-in", &[("time", s)]),
        (Some(s), false) => tf("lite.thread.light.lasts", &[("time", s)]),
        (None, true) => t("lite.thread.light.charging").into(),
        (None, false) => p.clone(),
    };
    let name = t("lite.thread.light.battery");
    let mut o = dots("battery", Scene::Battery(b.percent as f32 / 100.0), word(&p), name, &p, &foot, (if b.charging { t("lite.thread.light.charging").into() } else { format!("{name}, {p}") }, foot.clone()), if b.percent < 15 && !b.charging { ORANGE } else { GREEN });
    (o.live, o.open) = (b.charging, lite("settings", "open display"));
    Some(o)
}

fn film(f: &Film) -> Thing {
    let at = crate::cards::clock(f.seen as f64);
    let left = tf("lite.thread.light.film-left", &[("time", &tp("lite.thread.light.minutes", ((f.long - f.seen) / 60).max(1), &[]))]);
    let stop = tf("lite.thread.light.film-at", &[("time", &at)]);
    let mut o = dots("film", Scene::Film, word(&at), &f.title, &at, &left, (f.title.clone(), format!("{stop}. {}", capital(&left))), VIOLET);
    (o.filled, o.wish, o.face) = (true, wish((2, 1), (2, 1)), Face::Dots { foot: capital(&left), side: stop });
    o.open = lite("videos", &format!("play {}", serde_json::json!({ "video_ids": [f.id], "start_at_s": f.seen })));
    o
}

fn alarm(a: &(i64, String), now: i64) -> Thing {
    let (at, name) = (hour(a.0), if a.1.is_empty() { t("lite.thread.light.alarm") } else { &a.1 });
    let m = Moment { at: a.0, when: When::Next, ..Default::default() };
    let far = tp("lite.thread.in.hours", ((a.0 - now + 1800) / 3600).max(1), &[]);
    let day = rows::day(day_of(m.at), day_of(now));
    let mut o = dots("alarm", Scene::Dawn, word(&at), name, &at, &capital(&far), (tf("lite.thread.light.next", &[("what", name), ("time", &at)]), format!("{}, {far}", capital(&day))), PINK);
    (o.wish, o.face, o.open) = (wish((2, 1), (2, 1)), Face::Dots { foot: capital(&far), side: capital(&day) }, lite("clock", "show alarms"));
    o
}

fn moon_thing(now: i64) -> Thing {
    let p = moon(now);
    let n = format!("{}%", (p * 100.0).round());
    let grows = moon(now + 86_400) > p;
    let foot = t(if p > 0.97 { "lite.thread.light.moon-full" } else if p < 0.03 { "lite.thread.light.moon-new" } else if grows { "lite.thread.light.moon-grows" } else { "lite.thread.light.moon-wanes" });
    let name = t("lite.thread.light.moon");
    let mut o = dots("moon", Scene::Moon(p), word(&n), name, &n, foot, (format!("{name}, {n}"), foot.into()), BLUE);
    (o.filled, o.live) = (true, true);
    o
}

fn week(raw: &Raw, today: NaiveDate) -> Option<Thing> {
    let all: f32 = raw.week.iter().sum();
    if all < 1.0 {
        return None;
    }
    let most = raw.week.iter().copied().fold(8.0, f32::max);
    let i = (0..7).max_by(|a, b| raw.week[*a].total_cmp(&raw.week[*b]))?;
    let hours = tp("lite.thread.light.hours", all.round() as i64, &[]);
    let full = tf("lite.thread.light.week-full", &[("day", t(rows::DAYS[i])), ("time", &tp("lite.thread.light.hours", raw.week[i].round().max(1.0) as i64, &[]))]);
    let name = t("lite.thread.light.week");
    let mut o = dots("week", Scene::Week { full: raw.week.map(|h| h / most), today: today.weekday().num_days_from_monday() as u8 }, word(format!("{}", all.round())), name, &hours, &capital(&full), (format!("{name}, {hours}"), capital(&full)), GREEN);
    (o.wish, o.open) = (wish((2, 2), (2, 2)), lite("calendar", "show"));
    Some(o)
}

fn timer(l: &Live, raw: &Raw, now: i64) -> Option<Thing> {
    let (end, name) = l.timer.map(|e| (e, String::new())).into_iter().chain(raw.timer.as_ref().map(|x| (x.0, x.2.clone()))).filter(|x| x.0 > now).min()?;
    let name = if name.is_empty() { t("lite.thread.light.timer").to_string() } else { name };
    let at = tf("lite.thread.light.ready-at", &[("time", &hour(end))]);
    let mut o = dots("timer", Scene::Cup, Number::Until(end), &name, &hour(end), &at, (name.clone(), at.clone()), AMBER);
    (o.filled, o.live, o.open) = (true, true, lite("clock", "show timers"));
    Some(o)
}

fn paper(m: &Moment, body: &str) -> Thing {
    let mut o = dots(&m.id, Scene::Page, Number::None, &m.title, &hour(m.at), "", (m.title.clone(), m.sub.clone()), GREEN);
    (o.face, o.wish, o.open) = (Face::Paper(body.into()), wish((2, 2), (2, 3)), m.open.clone());
    o
}

fn tomorrow(raw: &Raw, now: i64) -> Option<Thing> {
    let d = day_of(start(now)) + Duration::days(1);
    let (a, b) = bounds(d);
    // (What comes before five is of tonight.)
    let a = a + 5 * 3600;
    let all: Vec<&Moment> = raw.rows.iter().filter(|m| m.app == "calendar" && m.at < b + 5 * 3600 && m.at.max(m.end - 1) >= a).collect();
    if all.is_empty() {
        return None;
    }
    let says = all.iter().take(3).map(|m| if m.all_day { m.title.clone() } else { tf("lite.thread.light.next", &[("what", &m.title), ("time", &hour(m.at))]) }).collect::<Vec<_>>().join("\n");
    let name = t("lite.thread.tomorrow");
    let mut o = dots("tomorrow", Scene::Dawn, word(all.len().to_string()), name, "", "", (name.into(), says.replace('\n', ", ")), AMBER);
    (o.face, o.open) = (Face::Words(says), lite("calendar", "show"));
    Some(o)
}

fn files(all: &[&Moment]) -> Option<Thing> {
    let last = all.last()?;
    let n = tp("lite.thread.files", all.len() as i64, &[]);
    let mut o = dots("files", Scene::Page, word(all.len().to_string()), &n, &hour(last.at), &last.title, (last.title.clone(), last.sub.clone()), SKY);
    (o.open, o.wish) = (last.open.clone(), wish((1, 1), (2, 2)));
    Some(o)
}

// The board of now: what is certain is full of colour, what waits for a decision has no shape.

fn now_event(m: &Moment, raw: &Raw, now: i64) -> Thing {
    let far = if m.when == When::Now { tf("lite.thread.light.until", &[("time", &hour(m.end))]) } else { rows::far(m, now) };
    let mut o = event(m, now, true);
    // "Ann, Bob" are in the place's stead when there is none.
    let ends = if m.end > m.at { format!("{} – {}", hour(m.at), hour(m.end)) } else { hour(m.at) };
    o.big = m.title.clone();
    let then = raw.rows.iter().find(|x| x.app == "calendar" && !x.all_day && x.id != m.id && x.at >= m.at.max(m.end) && x.at < m.at + 12 * 3600);
    let says = Says { head: hour(m.at), sub: m.sub.clone(), note: capital(&far), ..Default::default() };
    o.says(says).row("lite.thread.light.row.time", ends).row("lite.thread.light.row.where", &m.sub).row("lite.thread.light.row.left", capital(&far)).row("lite.thread.light.row.then", then.map_or(String::new(), |x| format!("{} {}", hour(x.at), x.title))).opens("lite.thread.open")
}

fn now_weather(w: &Weather, now: i64) -> Option<Thing> {
    let o = weather_at(w, now, now)?;
    let today = day_of(now);
    let next = w.daily.iter().filter_map(|d| Some((d.date.parse::<NaiveDate>().ok()?, d))).filter(|d| d.0 > today);
    let name = |d: NaiveDate| t(rows::DAYS[d.weekday().num_days_from_monday() as usize]);
    let says = Says {
        head: o.value.clone(),
        sub: if let Face::Dots { foot, .. } = &o.face { foot.clone() } else { String::new() },
        days: next.clone().take(3).map(|(d, f)| (name(d).chars().take(3).collect(), weather::temp_text(f.max))).collect(),
        ..Default::default()
    };
    let mut o = o.says(says).row("lite.thread.light.row.where", &w.place);
    o.big = format!("{}, {}", o.name, o.value);
    o.near.rows.extend(next.take(5).map(|(d, f)| (capital(name(d)), format!("{}, {}", sky_word(f.code), tf("lite.thread.light.from-to", &[("min", &weather::temp_text(f.min)), ("max", &weather::temp_text(f.max))]).to_lowercase()))));
    Some(o)
}

/// What comes after the first appointment, today and until tomorrow at noon.
fn later(all: &[&Moment], now: i64) -> Option<Thing> {
    let first = all.first()?;
    let at = |m: &Moment| if day_of(m.at) == day_of(now) { hour(m.at) } else { format!("{} {}", t(rows::DAYS[day_of(m.at).weekday().num_days_from_monday() as usize]).chars().take(3).collect::<String>(), hour(m.at)) };
    let lines: Vec<(String, String)> = all.iter().map(|m| (at(m), m.title.clone())).collect();
    let name = t("lite.thread.light.later");
    let mut o = dots("later", if first.at - now > 6 * 3600 { Scene::Dawn } else { Scene::Steps }, Number::None, name, &lines[0].0, "", (all.iter().take(2).map(|m| m.title.as_str()).collect::<Vec<_>>().join(", "), String::new()), VIOLET);
    o.open = lite("calendar", "show");
    o.near.rows = all.iter().zip(&lines).map(|(m, l)| (l.0.clone(), if m.sub.is_empty() { l.1.clone() } else { format!("{}, {}", l.1, m.sub) })).take(6).collect();
    Some(o.says(Says { lines: lines.into_iter().take(3).collect(), ..Default::default() }).opens("lite.thread.light.act.calendar"))
}

/// The first hours of today with nothing in them, among the appointments there still are.
fn gap(events: &[&Moment], now: i64) -> Option<(i64, i64)> {
    let end = local(day_of(now), "21:00");
    // From a quarter of an hour.
    let mut from = (now + 899) / 900 * 900;
    let mut busy: Vec<(i64, i64)> = events.iter().map(|m| (m.at, if m.end > m.at { m.end } else { m.at + 3600 })).filter(|b| b.1 > now && b.0 < end).collect();
    busy.sort_unstable();
    if busy.is_empty() {
        return None;
    }
    for (a, b) in busy.into_iter().chain([(end, end)]) {
        if a - from >= 3600 {
            return Some((from, a));
        }
        from = from.max(b);
    }
    None
}

fn free(events: &[&Moment], open: &[&Moment], raw: &Raw, now: i64) -> Option<Thing> {
    let (a, b) = gap(events, now)?;
    let long = tp("lite.thread.light.hours", ((b - a) / 3600).max(1), &[]);
    let name = tf("lite.thread.light.free-for", &[("time", &long)]);
    let from = tf("lite.thread.light.free-from", &[("time", &hour(a))]);
    let sky = raw.weather.as_ref().and_then(|w| weather_at(w, a, now)).filter(|_| a - now > 3600);
    let sub = sky.as_ref().map_or(from.clone(), |s| format!("{from}. {}, {}", s.name, s.value));
    let mut o = dots("free", Scene::Sun, Number::None, &name, &hour(a), "", (name.clone(), sub.clone()), AMBER);
    (o.filled, o.open) = (true, lite("calendar", "show"));
    let mut o = o.says(Says { sub, ..Default::default() }).row("lite.thread.light.row.time", format!("{} – {}", hour(a), hour(b)));
    if let Some(s) = sky {
        o = o.row("lite.thread.light.row.sky", format!("{}, {}", s.name, s.value));
    }
    for m in open.iter().take(3) {
        o = o.row("lite.thread.light.todo", &m.title);
    }
    Some(o.opens("lite.thread.light.act.calendar"))
}

/// Something that waits: a question of somebody, an answer that was not sent.
fn waits(w: &Waiting, aside: bool, now: i64) -> Thing {
    let m = Moment { at: w.at, ..Default::default() };
    let when = rows::when(&m, now);
    let name = if w.draft { t("lite.thread.light.unsent").to_string() } else { w.who.clone() };
    let mut o = dots(&w.id, Scene::Door, Number::None, &name, &when, "", (if w.draft { name.clone() } else { format!("“{}”", w.says) }, w.who.clone()), if w.draft { ORANGE } else { GREEN });
    (o.wish, o.open, o.live) = (wish((2, 1), (2, 1)), w.open.clone(), true);
    o.near.quick = 2;
    if aside {
        o.filled = true;
        o = o.says(Says { sub: t(if w.draft { "lite.thread.light.left-there" } else { "lite.thread.light.no-answer" }).into(), ..Default::default() });
        return o.act("lite.thread.undo", Do::Sure(w.id.clone(), false));
    }
    o.waits = true;
    let o = o.says(Says { sub: if w.draft { w.says.clone() } else { format!("“{}”", w.says) }, quote: !w.draft, note: if w.draft { w.who.clone() } else { String::new() }, ..Default::default() });
    let o = o.row("lite.thread.light.row.who", &w.who).row("lite.thread.light.row.about", &w.subject).row("lite.thread.light.row.when", capital(&when)).row("lite.thread.light.row.says", if w.draft { &w.says } else { "" });
    let what = Do::Sure(w.id.clone(), true);
    if w.draft { o.opens("lite.thread.light.act.read").act("lite.thread.light.act.leave", what) } else { o.opens("lite.thread.light.act.answer").act("lite.thread.light.act.no-need", what) }
}

fn now_music(l: &Live) -> Option<Thing> {
    let tr = l.track.as_ref()?;
    let mut o = music(l)?;
    (o.filled, o.name, o.wish) = (true, tr.title.clone(), wish((2, 1), (2, 1)));
    o.near.quick = 1;
    let says = Says { sub: tr.artist.clone(), ..Default::default() };
    Some(o.says(says).act(if tr.playing { "lite.thread.light.act.pause" } else { "lite.thread.light.act.play" }, Do::Play(tr.title.clone())).opens("lite.thread.open"))
}

/// One of the older widgets, with its words where those of now have them.
fn plainly(o: Thing) -> Thing {
    let (head, sub, note) = match (&o.face, &o.number) {
        (Face::Dots { foot, side }, Number::Word(n)) => (n.clone(), side.clone(), foot.clone()),
        (Face::Dots { foot, side }, _) => (String::new(), side.clone(), foot.clone()),
        _ => return o,
    };
    let head = if head.chars().count() > 5 { String::new() } else { head };
    let line = o.line.clone();
    let note = if note == head { String::new() } else { note };
    let mut o = o.says(Says { head, sub, note, ..Default::default() });
    if !line.is_empty() {
        o.near.rows.push((o.value.clone(), line));
    }
    o.opens("lite.thread.open")
}

/// What is going on: the next appointment, the sky, what waits, what comes later, the free
/// hours, what there is to do, and the music; then, while there is room, the rest.
#[allow(clippy::too_many_arguments)]
fn now_things(raw: &Raw, live: &Live, now: i64, events: &[&Moment], open: &[&Moment], done: usize, shots: &[&Moment], post: &[&Moment], docs: &[&Moment], i: usize) -> Vec<Thing> {
    let coming: Vec<&Moment> = raw.rows.iter().filter(|m| m.app == "calendar" && !m.all_day && m.at.max(m.end) >= now && m.at < bounds(day_of(now)).1 + 12 * 3600).collect();
    let near = coming.first().copied().filter(|m| events.iter().any(|e| e.id == m.id) || m.at < now + 4 * 3600);
    let after: Vec<&Moment> = coming.iter().copied().filter(|m| near.is_none_or(|n| n.id != m.id)).collect();
    let today: Vec<&Moment> = coming.iter().copied().filter(|m| day_of(m.at) == day_of(now)).collect();
    let aside = |w: &Waiting| live.just.as_ref().is_some_and(|j| j.0 == w.id && now - j.1 <= BACK);
    let mut asks = raw.waits.iter().filter(|w| !live.sure.contains(&w.id) || aside(w)).map(|w| waits(w, aside(w), now));
    let list = if open.is_empty() { todo(open, done).map(plainly) } else { Some(Thing { near: Near { acts: vec![(t("lite.thread.open").into(), Do::Open(lite("tasks", "show")))], ..Default::default() }, ..todo_list(open, 12) }) };
    let tall = wish((1, 2), (2, 2));
    let first = asks.next();
    let second = asks.next();
    let mut v = vec![near.map(|m| now_event(m, raw, now)), raw.weather.as_ref().and_then(|w| now_weather(w, now)), first, later(&after, now), free(&today, open, raw, now), list, second, now_music(live)];
    let mut rest = vec![timer(live, raw, now).map(plainly)];
    rest.push(live.battery.as_ref().filter(|b| b.charging || b.percent < 30).and_then(|_| battery(live)).map(plainly));
    if i == 3 {
        rest.push(raw.alarm.as_ref().map(|a| plainly(alarm(a, now))));
    }
    rest.push(raw.note.as_ref().map(|(m, s)| Thing { wish: wish((2, 1), (2, 1)), ..paper(m, s) }));
    rest.push(raw.film.as_ref().map(|f| plainly(film(f))).filter(|_| i >= 2));
    rest.push(mail(post).map(plainly));
    rest.push(photos("photos", "", shots, tall));
    rest.push(photos("ago", t("lite.thread.light.ago"), &raw.ago.iter().collect::<Vec<_>>(), tall));
    rest.push(week(raw, day_of(start(now))).map(plainly));
    rest.push(files(docs).map(plainly));
    rest.push(battery(live).map(plainly));
    let mut rest = rest.into_iter().flatten();
    // Those that come only now and then take the places that are free, the others stay where they are.
    for p in v.iter_mut().filter(|p| p.is_none()) {
        let had = rest.next();
        *p = had;
    }
    let mut out: Vec<Thing> = Vec::new();
    for o in v.into_iter().flatten() {
        if out.iter().all(|x| x.key != o.key) {
            out.push(o);
        }
    }
    out
}

/// The day as it is now.
pub fn build(raw: &Raw, live: &Live, now: i64) -> Day {
    let edge = starts(now);
    let cur = part_of(now);
    let today = day_of(edge[0]);
    let of = |app: &str, a: i64, b: i64| raw.rows.iter().filter(|m| m.app == app && m.at >= a && m.at < b).collect::<Vec<_>>();
    let open: Vec<&Moment> = raw.rows.iter().filter(|m| m.app == "tasks" && m.when != When::Past && m.at < edge[4]).collect();
    let done = |a, b| raw.rows.iter().filter(|m| m.app == "tasks" && m.when == When::Past && m.at >= a && m.at < b).count();
    let mut parts = Vec::new();
    for i in 0..4 {
        let (a, b) = (edge[i], edge[i + 1]);
        let (is_now, past) = (i == cur, i < cur);
        let mut v: Vec<Option<Thing>> = Vec::new();
        let events: Vec<&Moment> = raw.rows.iter().filter(|m| m.app == "calendar" && !m.all_day && m.at < b && m.at.max(m.end) >= a && (!is_now || m.at.max(m.end) >= now)).collect();
        // Now: also what comes later, when it is near.
        let next = raw.rows.iter().find(|m| m.app == "calendar" && !m.all_day && m.at >= b && m.at < now + 4 * 3600).filter(|_| is_now && events.is_empty());
        let shots = of("photos", a, b);
        let tall = wish((1, 2), (2, 2));
        let clear = |at: i64| raw.weather.as_ref().and_then(|w| weather_at(w, at, now));
        if is_now {
            // (What waits for an answer has its own widget.)
            let post: Vec<&Moment> = of("mail", edge[0].max(now - 8 * 3600), b).into_iter().filter(|m| !raw.waits.iter().any(|w| w.id == m.id)).collect();
            v.extend(now_things(raw, live, now, &events, &open, done(edge[0], b), &shots, &post, &of("files", edge[0], b), i).into_iter().map(Some));
        } else if past {
            v.push(photos("photos", "", &shots, wish((2, 2), (2, 3))));
            v.extend(events.iter().take(2).map(|m| Some(event(m, now, false))));
            let post = of("mail", a, b);
            v.push(if post.len() >= 4 { mail_list(&post) } else { mail(&post) });
            let n = done(a, b);
            v.push((n > 0).then(|| todo(&[], n)).flatten());
            v.extend(of("notes", a, b).iter().rev().take(2).map(|m| Some(seen(m, now))));
            v.push(files(&of("files", a, b)));
            v.extend(of("chat", a, b).iter().rev().take(1).map(|m| Some(seen(m, now))));
        } else {
            v.push(if i == 3 { Some(moon_thing(b - 6 * 3600)) } else { clear(a + 2 * 3600) });
            v.extend(events.iter().take(3).enumerate().map(|(n, m)| Some(event(m, now, n == 0))));
            if i == 3 {
                v.push(raw.alarm.as_ref().map(|a| alarm(a, now)));
            }
            if i >= 2 {
                v.push(raw.film.as_ref().map(film).filter(|_| i == 2));
                v.push(photos("ago", t("lite.thread.light.ago"), &raw.ago.iter().collect::<Vec<_>>(), tall));
                v.push(week(raw, today));
                v.push(tomorrow(raw, now));
            }
            v.push((!open.is_empty()).then(|| todo_list(&open, 3)));
        }
        let mut things: Vec<Thing> = v.into_iter().flatten().map(|o| if o.near.acts.is_empty() { o.opens("lite.thread.open") } else { o }).collect();
        things.truncate(MOST);
        let first = events.iter().find(|m| m.at >= now.max(a)).copied().or(next);
        let line = says(i, is_now, past, first, &open, things.len(), clear(if is_now { now } else { a + 2 * 3600 }).as_ref());
        let hour_of = if is_now { now } else { events.iter().map(|m| m.at).filter(|t| *t >= a).chain(shots.iter().map(|m| m.at)).chain((i == 3).then_some(a + 100 * 60)).min().unwrap_or(a + 2 * 3600) };
        let names = [["lite.thread.light.part.morning", "lite.thread.light.hello.morning"], ["lite.thread.light.part.afternoon", "lite.thread.light.hello.afternoon"], ["lite.thread.light.part.evening", "lite.thread.light.hello.evening"], ["lite.thread.light.part.night", "lite.thread.light.hello.night"]][i];
        parts.push(Part {
            name: t(if is_now { "lite.thread.now" } else { names[0] }).into(),
            hour: hour(hour_of),
            hello: t(names[1]).into(),
            date: {
                // (The night after midnight is still this part, and already tomorrow's date.)
                let d = if is_now { day_of(now) } else { today };
                format!("{} {}", t(rows::DAYS[d.weekday().num_days_from_monday() as usize]), d.day())
            },
            line,
            color: [AMBER, BLUE, PINK, VIOLET][i],
            now: is_now,
            things,
        });
    }
    Day { parts, clumps: clumps(raw, &edge, now) }
}

/// One sentence for a part of the day.
fn says(i: usize, now: bool, past: bool, first: Option<&Moment>, open: &[&Moment], things: usize, sky: Option<&Thing>) -> String {
    let mut v = Vec::new();
    if past {
        return if things == 0 { t("lite.thread.light.quiet").into() } else { tp("lite.thread.things", things as i64, &[]) + "." };
    }
    if let Some(m) = first {
        v.push(tf("lite.thread.light.next", &[("what", &m.title), ("time", &hour(m.at))]));
    }
    if !open.is_empty() && (now || i == 3) {
        v.push(tp("lite.thread.light.left-todo", open.len() as i64, &[]));
    }
    if v.len() < 2 {
        if let Some(Thing { name, big, value, .. }) = sky {
            v.push(if big.contains(name.as_str()) { big.clone() } else { format!("{name}, {value}") });
        }
    }
    if v.is_empty() {
        return t("lite.thread.light.free").into();
    }
    v.iter().map(|s| capital(s) + ".").collect::<Vec<_>>().join(" ")
}

/// A thing of an app as a scene.
fn seen(m: &Moment, now: i64) -> Thing {
    let (scene, color) = match m.app.as_str() {
        "calendar" => (event_scene(m), PINK),
        "tasks" => (Scene::Tasks { done: u8::from(m.when == When::Past), of: 1 }, GREEN),
        "mail" => (Scene::Door, ORANGE),
        "photos" => (Scene::Arriving(Some(1.0)), SKY),
        "music" => (Scene::Music, VIOLET),
        "contacts" => (Scene::Cup, PINK),
        "chat" => (Scene::Call, BLUE),
        "videos" => (Scene::Film, VIOLET),
        _ => (Scene::Page, GREEN),
    };
    let when = rows::when(m, now);
    let sub = [&m.sub, &m.place, &when].into_iter().find(|s| !s.is_empty()).cloned().unwrap_or_default();
    let mut o = dots(&m.id, scene, Number::None, &rows::name(m), &when, &when, (rows::name(m), sub), color);
    (o.live, o.open) = (true, m.open.clone());
    if m.is_group() {
        o.open = m.inside.last().map(|l| l.open.clone()).unwrap_or_default();
    }
    o
}

/// The things that stand between the parts of the day: before now what was done, after it
/// what comes. Never so near that one covers another.
fn clumps(raw: &Raw, edge: &[i64; 5], now: i64) -> Vec<Clump> {
    const APART: f32 = 0.2;
    // The middle of a part is where its name stands, and now is where now is.
    let cur = part_of(now);
    let mut stops: Vec<(i64, f32)> = (0..4).map(|i| (if i == cur { now } else { (edge[i] + edge[i + 1]) / 2 }, i as f32)).collect();
    stops.insert(0, (stops[0].0.min(edge[0]) - 86_400, -1.0));
    stops.push((edge[4] + 6 * 86_400, 4.5));
    let place = |at: i64| {
        let w = stops.windows(2).find(|w| at >= w[0].0 && at < w[1].0)?;
        Some(w[0].1 + (w[1].1 - w[0].1) * (at - w[0].0) as f32 / (w[1].0 - w[0].0).max(1) as f32)
    };
    // What one looks for first.
    let rank = |m: &Moment| match m.app.as_str() {
        "calendar" | "contacts" => 0,
        "photos" | "chat" => 2,
        "files" => 4,
        a if a.starts_with("board:") || a.starts_with("lite-") => 3,
        "mail" | "notes" | "tasks" => 1,
        _ => 5,
    };
    let mut all: Vec<&Moment> = raw.rows.iter().filter(|m| rank(m) < 5 && (m.app != "tasks" || m.when != When::Now) && !m.title.is_empty()).collect();
    all.sort_by_key(|m| (rank(m), (m.at - now).abs()));
    let mut out: Vec<Clump> = Vec::new();
    for m in all {
        let Some(at) = place(m.at) else { continue };
        let clear = |x: f32| (0..4).all(|i| (x - i as f32).abs() >= APART) && out.iter().all(|c| (c.at - x).abs() >= APART);
        // A little to the side, when its own place is taken.
        if let Some(x) = [0.0, 0.1, -0.1, 0.2, -0.2].into_iter().map(|d| at + d).find(|x| clear(*x)) {
            out.push(Clump { at: x, thing: seen(m, now) });
        }
        if out.len() >= 16 {
            break;
        }
    }
    out.sort_by(|a, b| a.at.total_cmp(&b.at));
    out
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use lite_sys::media::Source;

    pub fn at(h: &str) -> i64 {
        local(NaiveDate::from_ymd_opt(2026, 12, 30).unwrap(), h)
    }

    fn m(app: &str, title: &str, h: &str) -> Moment {
        Moment { id: format!("{app}:{title}"), app: app.into(), title: title.into(), at: at(h), when: if at(h) > at("16:20") { When::Next } else { When::Past }, ..Default::default() }
    }

    pub fn full() -> (Raw, Live) {
        let mut rows = vec![m("mail", "Permit", "09:12"), m("notes", "The library", "15:40"), m("mail", "The table", "15:50"), Moment { end: at("20:00"), sub: "Harbour".into(), ..m("calendar", "Marta", "18:00") }];
        rows.extend(["Send the report", "Buy bread"].map(|s| Moment { when: When::Now, at: at("16:20"), ..m("tasks", s, "16:20") }));
        rows.push(Moment { picture: Some("/a.jpg".into()), place: "Breakfast".into(), ..m("photos", "a.jpg", "08:05") });
        rows.sort_by_key(|m| m.at);
        let hour = |h: usize, code| weather::Hour { time: format!("2026-12-30T{h:02}:00"), code, temp: Some(9.0), day: h < 17 };
        let w = Weather { place: "Trieste".into(), lat: 0.0, lon: 0.0, timezone: None, code: 61, temp: Some(9.0), feels: None, hourly: (15..24).map(|h| hour(h, if h < 19 { 61 } else { 0 })).collect(), offset: 0, daily: Vec::new(), at: 0 };
        let raw = Raw { note: Some((rows.iter().find(|m| m.app == "notes").cloned().unwrap(), "A new library".repeat(20))), rows, week: [5.0, 6.0, 8.0, 0.0, 0.0, 0.0, 0.0], alarm: Some((at("07:10") + 86_400, String::new())), weather: Some(w), film: Some(Film { id: "f".into(), title: "Sintel".into(), at: at("00:10"), seen: 2460, long: 3120 }), ..Default::default() };
        let live = Live { track: Some(Track { title: "Harbour lights".into(), artist: "A".into(), cover: String::new(), playing: true, source: Source::Lite }), ..Default::default() };
        (raw, live)
    }

    /// A day with something in every place, at twelve past nine.
    pub fn busy() -> (Raw, Live) {
        let (mut raw, live) = full();
        let ends = |a: &str, b: &str, title: &str, sub: &str| Moment { end: at(b), sub: sub.into(), when: When::Next, ..m("calendar", title, a) };
        raw.rows = vec![ends("09:30", "10:30", "Design review", "Room 2, with Ann and Jonas"), ends("13:00", "14:30", "Lunch at Carla's", "Harbour street"), ends("20:30", "22:00", "Dinner with Julia", "")];
        raw.rows.extend(["Call the plumber", "Buy bread", "Renew the loan"].map(|s| Moment { when: When::Now, at: at("09:12"), ..m("tasks", s, "09:12") }));
        let hour = |h: usize| weather::Hour { time: format!("2026-12-30T{h:02}:00"), code: if h < 12 { 61 } else { 0 }, temp: Some(11.0), day: (7..17).contains(&h) };
        let days = [("2026-12-30", 61, 13.0), ("2026-12-31", 0, 13.0), ("2027-01-01", 0, 12.0), ("2027-01-02", 3, 10.0), ("2027-01-03", 3, 9.0)];
        raw.weather = raw.weather.map(|w| Weather { code: 61, temp: Some(11.0), hourly: (8..24).map(hour).collect(), daily: days.map(|(d, code, max)| weather::Day { date: d.into(), code, min: Some(6.0), max: Some(max) }).into(), ..w });
        let ask = |id: &str, who: &str, subject: &str, says: &str, draft| Waiting { id: id.into(), who: who.into(), subject: subject.into(), says: says.into(), at: at("09:04"), draft, open: lite("mail", "open") };
        raw.waits = vec![ask("a", "Ann Rivers", "Plants for the terrace", "Is Saturday at ten at the nursery fine for you?", false), ask("b", "The neighbours", "Work on the terrace", "Dear neighbours, on the 11th we start the work on the terrace. It takes about a week.", true)];
        (raw, live)
    }

    #[test]
    fn the_board_of_now_is_what_is_going_on() {
        let (raw, live) = full();
        let d = build(&raw, &live, at("16:20"));
        assert_eq!(d.parts.len(), 4);
        assert_eq!(d.parts.iter().position(|p| p.now), Some(1));
        let now = &d.parts[1];
        assert_eq!(now.hour, "16:20");
        let keys: Vec<&str> = now.things.iter().map(|t| t.key.as_str()).collect();
        assert_eq!(keys, ["calendar:Marta", "weather", "notes:The library", "mail", "free", "tasks", "week", "music"]);
        assert_eq!((now.things[0].scene, now.things[1].scene), (Scene::Road, Scene::Rain));
        assert!(now.things[0].filled && now.things[1].live && now.things[7].live);
        // Nothing until the appointment at six.
        assert_eq!(now.things[4].near.rows[0].1, "16:30 – 18:00");
        assert!(now.things.iter().filter(|t| t.dots()).all(|t| t.open == Open::Nothing || !t.near.acts.is_empty()));
        assert_eq!(d.parts[0].hour, "8:05");
        assert!(matches!(d.parts[0].things[0].face, Face::Picture { .. }));
        assert!(d.parts[3].things.iter().any(|t| t.scene == Scene::Dawn) && d.parts[3].things.iter().any(|t| matches!(t.scene, Scene::Week { .. })));
    }

    #[test]
    fn what_waits_has_no_shape_until_it_is_decided() {
        let (mut raw, mut live) = full();
        let ask = |id: &str, draft| Waiting { id: id.into(), who: "Ann".into(), subject: "Saturday".into(), says: "Is ten fine?".into(), at: at("15:00"), draft, open: lite("mail", "open") };
        raw.waits = vec![ask("a", false), ask("b", true)];
        let of = |raw: &Raw, live: &Live, s: i64, k: &str| build(raw, live, at("16:20") + s).parts[1].things.iter().find(|t| t.key == k).cloned();
        let a = of(&raw, &live, 0, "a").unwrap();
        assert!(a.waits && !a.filled && a.near.acts[1].1 == Do::Sure("a".into(), true));
        assert!(of(&raw, &live, 0, "b").unwrap().waits);
        // It needs no answer: for a moment that can be taken back, then it is gone.
        live.sure.insert("a".into());
        live.just = Some(("a".into(), at("16:20")));
        let a = of(&raw, &live, 2, "a").unwrap();
        assert!(!a.waits && a.filled && a.near.acts[0].1 == Do::Sure("a".into(), false));
        assert_eq!(of(&raw, &live, BACK + 1, "a"), None);
    }

    #[test]
    fn free_hours_are_between_appointments() {
        let e = |a: &str, b: &str| Moment { end: at(b), ..m("calendar", a, a) };
        let gap = |v: &[Moment]| super::gap(&v.iter().collect::<Vec<_>>(), at("16:20"));
        assert_eq!(gap(&[]), None);
        assert_eq!(gap(&[e("18:00", "19:00")]), Some((at("16:30"), at("18:00"))));
        assert_eq!(gap(&[e("16:00", "17:30"), e("18:00", "18:30")]), Some((at("18:30"), at("21:00"))));
        assert_eq!(gap(&[e("16:00", "20:30")]), None);
    }

    #[test]
    fn what_was_done_is_before_now_and_what_comes_after() {
        let (raw, live) = full();
        let d = build(&raw, &live, at("16:20"));
        let place = |k: &str| d.clumps.iter().find(|c| c.thing.key == k).map(|c| c.at);
        assert!(place("mail:Permit").unwrap() < 1.0 && place("calendar:Marta").unwrap() > 1.0, "{:?}", d.clumps);
        for w in d.clumps.windows(2) {
            assert!(w[1].at - w[0].at >= 0.19);
        }
    }

    #[test]
    fn a_new_computer_has_something_to_show_too() {
        for h in ["03:00", "08:00", "13:30", "19:00", "23:40"] {
            let d = build(&Raw::default(), &Live::default(), at(h));
            assert_eq!(d.parts.iter().filter(|p| p.now).count(), 1, "{h}");
            assert!(d.parts.iter().all(|p| !p.hour.is_empty() && !p.line.is_empty() && !p.hello.is_empty()));
        }
    }

    #[test]
    fn hours_and_the_moon() {
        assert_eq!(["00:00", "07:30", "10:05"].map(unpadded), ["0:00", "7:30", "10:05"]);
        assert_eq!([hour(at("08:05")), hour(at("00:07")), hour(at("16:20"))], ["8:05", "0:07", "16:20"]);
        assert_eq!([part_of(at("04:59")), part_of(at("05:00")), part_of(at("12:00")), part_of(at("21:59")), part_of(at("22:00"))], [3, 0, 1, 2, 3]);
        // Full on 2026-12-24, new on 2027-01-07.
        assert!(moon(at("02:00") - 6 * 86_400) > 0.98 && moon(at("20:00") + 8 * 86_400) < 0.02);
    }
}
