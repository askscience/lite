//! How each widget of a board looks. The measures are those of a screen of 1140 by 790;
//! [`crate::stage`] scales them to the real one.

use lite_sys::weather;
use lite_thread_core::board::{Kind, What, Widget};
use lite_ui::canvas::{fill_circle, fill_ring, fill_rrect, round_corners, shade_down, tone_body};
use lite_ui::color::{fade, mix_ok, oklch, rgba, to_oklch};
use lite_ui::i18n::{t, tf};
use lite_ui::text::baseline;
use lite_ui::tiny_skia::{Color, FillRule, FilterQuality, LineCap, LineJoin, Paint, PathBuilder, Pixmap, PixmapPaint, Stroke, Transform};
use lite_ui::{icon, Canvas, Text, Weight, R};
use serde_json::{Map, Value};

use crate::feeds::Feeds;
use crate::render;

pub const RADIUS: f32 = 28.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Look {
    #[default]
    Color,
    Dark,
    Light,
}

impl Look {
    pub const ALL: [Look; 3] = [Look::Color, Look::Dark, Look::Light];

    pub fn id(self) -> &'static str {
        ["color", "dark", "light"][self as usize]
    }

    pub fn of(id: &str) -> Look {
        Look::ALL.into_iter().find(|l| l.id() == id).unwrap_or_default()
    }

    pub fn name(self) -> &'static str {
        t(["lite.thread.board.color", "lite.thread.board.dark", "lite.thread.board.light"][self as usize])
    }

    pub fn next(self) -> Look {
        Look::ALL[(self as usize + 1) % 3]
    }

    pub fn ground(self) -> Color {
        if self == Look::Light { hex(0xebe9e5) } else { hex(0x08090c) }
    }

    pub fn ink(self) -> Color {
        if self == Look::Light { hex(0x17181c) } else { hex(0xf5f4f2) }
    }

    pub fn muted(self) -> Color {
        if self == Look::Light { hex(0x5d5e66) } else { hex(0x9d9ca1) }
    }

    /// What only hints.
    pub fn quiet(self) -> Color {
        if self == Look::Light { hex(0x8b8b91) } else { hex(0x6c6d75) }
    }
}

pub fn hex(v: u32) -> Color {
    rgba((v >> 16) as u8, (v >> 8) as u8, v as u8, 1.0)
}

/// What a touch on a widget does.
#[derive(Clone, Debug, PartialEq)]
pub enum Tap {
    Day(usize),
    /// A thing that lives on the board, and whether it is done after the touch.
    Tick(String, bool),
    /// A thing of Tasks: its list, its number there.
    Item(String, String, bool),
    Timer(f64),
    Play(String),
    /// A photo, in Photos.
    Photo(String),
    File(String),
}

/// What a widget needs to know besides what it shows.
pub struct Live<'a> {
    pub look: Look,
    pub feeds: &'a mut Feeds,
    pub state: &'a Map<String, Value>,
    /// The chosen day.
    pub day: Option<usize>,
    /// The timer's seconds left, and whether it runs.
    pub timer: Option<(f64, f64, bool)>,
    /// What plays, and whether it does.
    pub playing: Option<(String, bool)>,
    /// The total on its way to the new one.
    pub total: Option<f64>,
}

struct Skin {
    ground: Color,
    ink: Color,
    muted: Color,
    accent: Color,
    /// On the accent.
    on: Color,
    line: Color,
}

fn skin(kind: Kind, look: Look) -> Skin {
    let hue = hex(kind.hue());
    let long = matches!(kind, Kind::Days | Kind::Steps | Kind::Todo);
    match look {
        Look::Color if !long => {
            let ink = hex(0x15161a);
            Skin { ground: hue, ink, muted: fade(ink, 0.74), accent: ink, on: hue, line: fade(ink, 0.1) }
        }
        Look::Light => {
            let h = to_oklch(hue).2;
            Skin { ground: Color::WHITE, ink: hex(0x17181c), muted: hex(0x5f6068), accent: oklch(0.6, 0.17, h), on: Color::WHITE, line: rgba(0, 0, 0, 0.05) }
        }
        _ => Skin { ground: hex(if look == Look::Color { 0x1a1b20 } else { 0x16171b }), ink: hex(0xf5f4f2), muted: hex(0xa7a6a9), accent: hue, on: hex(0x131418), line: rgba(255, 255, 255, 0.07) },
    }
}

/// The colours of the days, on the map too.
pub fn day_color(i: usize) -> Color {
    hex([0xffbe55, 0x4fd1b5, 0xff86ad, 0x83b1ff, 0xab9aff][i % 5])
}

pub fn total(v: &[(String, f64)]) -> f64 {
    v.iter().map(|x| x.1).sum()
}

/// Thousands apart, and decimals only when there are some.
pub fn number(n: f64) -> String {
    let whole = (n - n.round()).abs() < 0.005;
    let s = if whole { format!("{:.0}", n) } else { format!("{n:.2}") };
    let (int, dec) = s.split_once('.').unwrap_or((&s, ""));
    let mut out = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 && int.len() > 4 {
            out.push('\u{202f}');
        }
        out.push(c);
    }
    if dec.is_empty() { out } else { format!("{out}{}{dec}", if matches!(lite_ui::i18n::language(), "en" | "ga" | "mt") { "." } else { "," }) }
}

fn amount(n: f64, unit: &str) -> String {
    if unit.is_empty() { number(n) } else { format!("{} {unit}", number(n)) }
}

pub fn clock(secs: f64) -> String {
    let s = secs.ceil().max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

pub fn ticked(state: &Map<String, Value>, what: &str) -> bool {
    state.get("tick").and_then(|t| t.get(what)).and_then(Value::as_bool).unwrap_or(false)
}

/// The words in lines, `lines` at most, the last one cut; gives where the next line goes.
#[allow(clippy::too_many_arguments)]
fn lines(cv: &mut Canvas, text: &mut Text, s: &str, (x, y): (f32, f32), size: f32, step: f32, color: Color, wide: f32, most: usize) -> f32 {
    let mut v = Vec::new();
    text.wrap(s, size, Weight::Regular, wide, &mut v);
    let cut = v.len() > most;
    for (i, (a, b)) in v.iter().take(most).enumerate() {
        let base = baseline(y + i as f32 * step, step, size);
        if cut && i + 1 == most {
            text.draw_fit(cv, s[*a..].trim(), x, base, size, Weight::Regular, color, wide);
        } else {
            text.draw(cv, s[*a..*b].trim_end(), x, base, size, Weight::Regular, color);
        }
    }
    y + v.len().min(most) as f32 * step
}

fn height(text: &Text, s: &str, size: f32, step: f32, wide: f32) -> f32 {
    let mut v = Vec::new();
    text.wrap(s, size, Weight::Regular, wide, &mut v);
    v.len() as f32 * step
}

/// Big light words, as wide as they may be.
fn big(cv: &mut Canvas, text: &mut Text, s: &str, x: f32, top: f32, size: f32, color: Color, wide: f32) {
    let mut z = size;
    while z > 18.0 && text.width(s, z, Weight::Light) > wide {
        z -= 2.0;
    }
    text.draw_fit(cv, s, x, baseline(top, size * 1.1, z), z, Weight::Light, color, wide);
}

fn cover(cv: &mut Canvas, pm: &Pixmap, w: f32, h: f32) {
    let s = cv.scale();
    let k = (w * s / pm.width() as f32).max(h * s / pm.height() as f32);
    let (dx, dy) = ((w * s - pm.width() as f32 * k) / 2.0, (h * s - pm.height() as f32 * k) / 2.0);
    let paint = PixmapPaint { quality: FilterQuality::Bilinear, ..Default::default() };
    cv.pixmap_mut().draw_pixmap(0, 0, pm.as_ref(), &paint, Transform::from_row(k, 0.0, 0.0, k, dx, dy), None);
}

fn caption(cv: &mut Canvas, text: &mut Text, title: &str, sub: &str, (w, h): (f32, f32), room: f32) {
    shade_down(cv, (0.0, h - 104.0, w, 104.0), 0.0, 0.0, Color::BLACK, 0.75, 1.0);
    let low = if sub.is_empty() { 0.0 } else { 21.0 };
    text.draw_fit(cv, title, 20.0, baseline(h - 39.0 - low, 23.0, 18.0), 18.0, Weight::Medium, Color::WHITE, w - 40.0 - room);
    if low > 0.0 {
        text.draw_fit(cv, sub, 20.0, baseline(h - 37.0, 21.0, 15.0), 15.0, Weight::Regular, hex(0xe2dfd9), w - 40.0 - room);
    }
}

fn pill(cv: &mut Canvas, text: &mut Text, s: &str, (x, y): (f32, f32), skin: &Skin) -> R {
    let w = text.width(s, 15.0, Weight::Medium) + 34.0;
    fill_rrect(cv, x, y, w, 34.0, 17.0, skin.accent);
    text.draw(cv, s, x + 17.0, baseline(y, 34.0, 15.0), 15.0, Weight::Medium, skin.on);
    (x, y, w, 34.0)
}

/// Draws a widget, `w` by `h` of its own units, `scale` pixels each. `px`: screen pixels
/// per unit, for the pictures. Gives where it can be touched.
#[allow(clippy::too_many_arguments)]
pub fn draw(o: &Widget, (w, h): (f32, f32), scale: f32, px: f32, place: (usize, usize), live: &mut Live, text: &mut Text) -> Option<(Pixmap, Vec<(R, Tap)>)> {
    let mut pm = Pixmap::new((w * scale).round().max(1.0) as u32, (h * scale).round().max(1.0) as u32)?;
    let skin = skin(o.kind, live.look);
    pm.fill(skin.ground);
    let mut cv = Canvas::scaled(pm.as_mut(), 0, 0, w.ceil() as u32, h.ceil() as u32, scale);
    let taps = body(&mut cv, o, (w, h), px, place, live, &skin, text);
    round_corners(&mut pm, RADIUS * scale);
    Some((pm, taps))
}

#[allow(clippy::too_many_arguments)]
fn body(cv: &mut Canvas, o: &Widget, (w, h): (f32, f32), px: f32, (_, rows): (usize, usize), live: &mut Live, skin: &Skin, text: &mut Text) -> Vec<(R, Tap)> {
    let mut taps = Vec::new();
    let (dev_w, dev_h) = ((w * cv.scale()) as u32, (h * cv.scale()) as u32);
    let hue = hex(o.kind.hue());
    // The ones that are a picture to the edge.
    match &o.what {
        What::Map(spots) => {
            let look = if live.look == Look::Light { render::Look::Light } else { render::Look::Dark };
            let size = ((w * px).round() as u32, (h * px).round() as u32);
            let ground = render::ground(look);
            cv.fill(ground);
            let chart = live.feeds.map(spots, size, cv.scale() / px, look);
            if let Some(c) = &chart {
                cover(cv, &c.pm, w, h);
            }
            let (at, ways) = chart.map(|c| (c.spots, c.ways)).unwrap_or_default();
            let on = |d: Option<usize>| if live.day.is_none() || d.is_none() || live.day == d { 1.0 } else { 0.15 };
            let first = spots.iter().find_map(|s| s.day);
            let many = spots.iter().any(|s| s.day.is_some() && s.day != first);
            // Each day has its colour; on a day alone each stretch has one.
            let stretch = |i: usize| spots[..i].iter().filter(|s| s.day.is_some()).count();
            let color = |i: usize| match spots[i].day {
                Some(d) if many => day_color(d),
                Some(_) => day_color(stretch(i)),
                None => hue,
            };
            for (wide, inner) in [(7.0, false), (4.0, true)] {
                for (i, line) in &ways {
                    let mut b = PathBuilder::new();
                    line.iter().enumerate().for_each(|(n, q)| if n == 0 { b.move_to(q.0 / px, q.1 / px) } else { b.line_to(q.0 / px, q.1 / px) });
                    if let Some(path) = b.finish() {
                        let stroke = Stroke { width: wide, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() };
                        let mut paint = Paint { anti_alias: true, ..Default::default() };
                        paint.set_color(fade(if inner { color(*i) } else { ground }, on(spots[*i].day)));
                        cv.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
                    }
                }
            }
            for (i, q) in at.iter().enumerate() {
                let on = on(spots[i].day);
                fill_circle(cv, q.0 / px, q.1 / px, 10.5, fade(ground, on));
                fill_circle(cv, q.0 / px, q.1 / px, 7.5, fade(color(i), on));
            }
            let ink = if live.look == Look::Light { hex(0x17181c) } else { hex(0xf5f4f2) };
            shade_down(cv, (0.0, h - 80.0, w, 80.0), 0.0, 0.0, ground, 0.85, 1.0);
            text.draw_fit(cv, &o.title, 20.0, baseline(h - 39.0, 23.0, 18.0), 18.0, Weight::Medium, ink, w - 40.0);
            return taps;
        }
        What::Image(path) => {
            tone_body(cv, (0.0, 0.0, w, h), 0.0, h, mix_ok(hue, Color::BLACK, 0.2), mix_ok(hue, Color::BLACK, 0.75));
            if let Some(p) = live.feeds.picture(path, dev_w, dev_h) {
                cover(cv, &p, w, h);
                taps.push(((0.0, 0.0, w, h), Tap::File(path.clone())));
            }
            caption(cv, text, &o.title, "", (w, h), 0.0);
            return taps;
        }
        What::Photos(of) => {
            tone_body(cv, (0.0, 0.0, w, h), 0.0, h, mix_ok(hue, Color::BLACK, 0.2), mix_ok(hue, Color::BLACK, 0.75));
            let found = live.feeds.shot(of);
            let sub = match &found {
                Some(Some(s)) => {
                    if let Some(p) = live.feeds.picture(&s.path, dev_w, dev_h) {
                        cover(cv, &p, w, h);
                    }
                    taps.push(((0.0, 0.0, w, h), Tap::Photo(s.id.clone())));
                    let year = chrono::DateTime::from_timestamp(s.at, 0).map(|d| d.format("%Y").to_string()).unwrap_or_default();
                    format!("{of}, {year}")
                }
                Some(None) => tf("lite.thread.board.no-photo", &[("what", of)]),
                None => String::new(),
            };
            caption(cv, text, &o.title, &sub, (w, h), 0.0);
            return taps;
        }
        What::Music(song) => {
            tone_body(cv, (0.0, 0.0, w, h), 0.0, h, mix_ok(hue, hex(0x2b1f4f), 0.35), hex(0x1d1638));
            // Low hills, for a song without a cover.
            for (i, (y, k)) in [(0.62, 0.45), (0.74, 0.62), (0.86, 0.8)].into_iter().enumerate() {
                let mut b = PathBuilder::new();
                b.move_to(0.0, h);
                b.line_to(0.0, h * y);
                let (a, z) = (h * (y - 0.13 + 0.05 * i as f32), h * (y + 0.09 - 0.04 * i as f32));
                b.cubic_to(w * 0.3, a, w * (0.45 + 0.1 * i as f32), z, w, h * (y - 0.06));
                b.line_to(w, h);
                b.close();
                if let Some(p) = b.finish() {
                    let mut paint = Paint { anti_alias: true, ..Default::default() };
                    paint.set_color(mix_ok(hue, hex(0x1d1638), k));
                    cv.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
                }
            }
            let (name, by) = song.split_once(',').unwrap_or((song, ""));
            caption(cv, text, name.trim(), by.trim(), (w, h), 56.0);
            let on = plays(live.playing.as_ref(), song);
            let (cx, cy) = (w - 39.0, h - 39.0);
            fill_circle(cv, cx, cy, 23.0, Color::WHITE);
            icon::draw(cv, if on { "ui/pause" } else { "ui/play" }, cx, cy, 20.0, hex(0x131418));
            taps.push(((cx - 26.0, cy - 26.0, 52.0, 52.0), Tap::Play(song.clone())));
            return taps;
        }
        _ => {}
    }
    let small = h < 260.0;
    let (top, low) = if small { (15.0, h - 14.0) } else { (17.0, h - 18.0) };
    let wide = w - 40.0;
    // The title, and what stands beside it.
    let list = if let What::List(name) = &o.what { live.feeds.list(name).map(|l| l.unwrap_or_default()) } else { None };
    let beside = match &o.what {
        What::Todo(v) => tf("lite.thread.board.done", &[("n", &v.iter().filter(|x| ticked(live.state, x)).count().to_string()), ("of", &v.len().to_string())]),
        What::List(_) => list.as_ref().filter(|l| !l.is_empty()).map(|l| tf("lite.thread.board.done", &[("n", &l.iter().filter(|x| x.done).count().to_string()), ("of", &l.len().to_string())])).unwrap_or_default(),
        What::Chart(v, unit) => amount(total(v), unit),
        What::People(v) if v.len() > 4 => v.len().to_string(),
        _ => String::new(),
    };
    let beside = match (beside.is_empty(), o.from.is_empty()) {
        (_, true) => beside,
        (true, _) => o.from.clone(),
        _ => format!("{} · {beside}", o.from),
    };
    let base = baseline(top, 22.0, 17.0);
    let room = if beside.is_empty() { 0.0 } else { text.width(&beside, 15.0, Weight::Regular) + 10.0 };
    if room > 0.0 {
        text.draw_right(cv, &beside, w - 20.0, base, 15.0, Weight::Regular, skin.muted);
    }
    text.draw_fit(cv, &o.title, 20.0, base, 17.0, Weight::Medium, skin.ink, wide - room);
    let y = top + 22.0;
    match &o.what {
        What::Days(v) => {
            let each = (low + 6.0 - y - 10.0) / v.len() as f32;
            for (i, (name, what)) in v.iter().enumerate() {
                let r = (8.0, y + 10.0 + i as f32 * each, w - 16.0, each);
                if live.day == Some(i) {
                    fill_rrect(cv, r.0, r.1, r.2, r.3, 18.0, skin.line);
                }
                let c = if live.look == Look::Light { oklch(0.6, 0.17, to_oklch(day_color(i)).2) } else { day_color(i) };
                let pad = if each > 90.0 { 12.0 } else { 5.0 };
                fill_circle(cv, 26.0, r.1 + pad + 13.0, 6.0, c);
                text.draw_fit(cv, name, 43.0, baseline(r.1 + pad, 26.0, 19.0), 19.0, Weight::Medium, skin.ink, w - 63.0);
                let most = (((each - pad - 31.0) / 22.0) as usize).max(1);
                if each > 48.0 {
                    lines(cv, text, what, (43.0, r.1 + pad + 30.0), 16.0, 22.0, skin.muted, w - 63.0, most);
                }
                taps.push((r, Tap::Day(i)));
            }
        }
        What::Steps(v) => {
            let (from, each) = (y + 14.0, (low - y - 14.0) / v.len() as f32);
            if v.len() > 1 {
                fill_rrect(cv, 24.0, from + 11.0, 2.0, each * (v.len() - 1) as f32, 1.0, fade(skin.accent, 0.35));
            }
            for (i, (when, what)) in v.iter().enumerate() {
                let y = from + i as f32 * each;
                fill_circle(cv, 25.0, y + 11.0, 5.0, skin.accent);
                text.draw_fit(cv, when, 43.0, baseline(y, 22.0, 16.0), 16.0, Weight::Medium, skin.ink, w - 63.0);
                lines(cv, text, what, (43.0, y + 22.0), 16.0, 21.0, skin.muted, w - 63.0, (((each - 24.0) / 21.0) as usize).max(1));
            }
        }
        What::Todo(_) | What::List(_) => {
            let own: Vec<(String, bool, Tap)> = match (&o.what, &list) {
                (What::Todo(v), _) => v.iter().map(|x| (x.clone(), ticked(live.state, x), Tap::Tick(x.clone(), !ticked(live.state, x)))).collect(),
                (What::List(name), Some(l)) => l.iter().map(|i| (i.title.clone(), i.done, Tap::Item(name.clone(), i.id.clone(), !i.done))).collect(),
                _ => Vec::new(),
            };
            if own.is_empty() {
                if list.is_some() {
                    lines(cv, text, t("lite.thread.board.no-list"), (20.0, y + 10.0), 16.0, 22.0, skin.muted, wide, 3);
                }
                return taps;
            }
            let end = low - 16.0;
            let mut y = y + 7.0;
            let done = own.iter().filter(|x| x.1).count();
            for (name, yes, tap) in &own {
                if y + 34.0 > end {
                    break;
                }
                let left = ((end - y - 16.0) / 22.0) as usize;
                let tall = height(text, name, 17.0, 22.0, wide - 33.0).min(22.0 * left.clamp(1, 2) as f32) + 16.0;
                let c = (30.5, y + 19.0, 10.5);
                if *yes {
                    fill_circle(cv, c.0, c.1, c.2, skin.accent);
                    icon::draw(cv, "ui/check", c.0, c.1, 13.0, skin.on);
                } else {
                    fill_ring(cv, (c.0 - c.2, c.1 - c.2, 21.0, 21.0, 10.5), (c.0 - 8.5, c.1 - 8.5, 17.0, 17.0, 8.5), skin.accent);
                }
                lines(cv, text, name, (53.0, y + 8.0), 17.0, 22.0, if *yes { skin.muted } else { skin.ink }, wide - 33.0, left.clamp(1, 2));
                taps.push(((8.0, y, w - 16.0, tall), tap.clone()));
                y += tall;
            }
            let n = own.len() as f32;
            let each = (wide - 5.0 * (n - 1.0)) / n;
            for i in 0..own.len() {
                fill_rrect(cv, 20.0 + i as f32 * (each + 5.0), low - 6.0, each, 6.0, 3.0, fade(skin.accent, if i < done { 1.0 } else { 0.2 }));
            }
        }
        What::Note(s) => {
            let (size, step) = if small { (16.0, 22.5) } else { (18.0, 25.5) };
            lines(cv, text, s, (20.0, y + if small { 5.0 } else { 8.0 }), size, step, skin.ink, wide, ((low - y - 6.0) / step) as usize);
        }
        What::Chart(v, _) => {
            let most = v.iter().map(|x| x.1).fold(0.0, f64::max).max(1e-9);
            let n = v.len() as f32;
            let gap = if n > 8.0 { 5.0 } else { 9.0 };
            let each = (wide - gap * (n - 1.0)) / n;
            let tall = (low - 24.0 - y - 8.0).max(6.0);
            for (i, (name, x)) in v.iter().enumerate() {
                let left = 20.0 + i as f32 * (each + gap);
                let bar = (tall * (x / most) as f32).max(6.0);
                fill_rrect(cv, left, low - 22.0 - bar, each, bar, 9.0f32.min(bar / 2.0).min(each / 2.0), fade(skin.accent, if *x > 0.0 { 1.0 } else { 0.25 }));
                let s = text.fit(name, 14.0, Weight::Regular, each + gap - 2.0);
                text.draw_center(cv, &s, left + each / 2.0, baseline(low - 17.0, 17.0, 14.0), 14.0, Weight::Regular, skin.muted);
            }
        }
        What::Event(main, more) => {
            let under = height(text, more, 15.0, 20.0, wide).min(40.0);
            big(cv, text, main, 20.0, low - under - 51.0, 46.0, skin.ink, wide);
            lines(cv, text, more, (20.0, low - under), 15.0, 20.0, skin.muted, wide, 2);
        }
        What::People(v) => {
            let disc = |cv: &mut Canvas, text: &mut Text, x: f32, y: f32, s: &str| {
                fill_circle(cv, x, y, 21.0, skin.ground);
                fill_circle(cv, x, y, 18.0, skin.accent);
                let first: String = s.chars().take(1).flat_map(char::to_uppercase).collect();
                text.draw_center(cv, &first, x, baseline(y - 18.0, 36.0, 15.0), 15.0, Weight::Medium, skin.on);
            };
            if v.len() > 4 {
                let step = 30.0f32.min((wide - 36.0) / (v.len() - 1) as f32);
                for (i, p) in v.iter().enumerate() {
                    disc(cv, text, 38.0 + i as f32 * step, low - 52.0, &p.0);
                }
                let names = v.iter().map(|p| p.0.as_str()).collect::<Vec<_>>().join(", ");
                text.draw_fit(cv, &names, 20.0, baseline(low - 22.0, 20.0, 15.0), 15.0, Weight::Regular, skin.muted, wide);
            } else {
                let two = v.len() > 2;
                let rows = v.len().div_ceil(2).max(1);
                let col = if two { wide / 2.0 } else { wide };
                let count = if two { rows } else { v.len() };
                let step = if count > 1 { 45.0 } else { 0.0 };
                for (i, (name, more)) in v.iter().enumerate() {
                    let (c, r) = if two { (i % 2, i / 2) } else { (0, i) };
                    let (x, y) = (20.0 + c as f32 * col, low - 18.0 - (count - 1 - r) as f32 * step);
                    disc(cv, text, x + 18.0, y, name);
                    let lift = if more.is_empty() { 10.0 } else { 19.0 };
                    text.draw_fit(cv, name, x + 44.0, baseline(y - lift, 20.0, 15.0), 15.0, Weight::Regular, skin.ink, col - 52.0);
                    text.draw_fit(cv, more, x + 44.0, baseline(y, 18.0, 14.0), 14.0, Weight::Regular, skin.muted, col - 52.0);
                }
            }
        }
        What::Money(v, unit) => {
            let sum = total(v).max(1e-9);
            big(cv, text, &amount(live.total.unwrap_or(total(v)), unit), 20.0, low - 88.0, 46.0, skin.ink, wide);
            let gaps = 4.0 * (v.len() - 1) as f32;
            let mut x = 20.0;
            for (i, (_, n)) in v.iter().enumerate() {
                let each = ((wide - gaps) * (n / sum) as f32).max(2.0);
                fill_rrect(cv, x, low - 35.0, each, 9.0, 4.5f32.min(each / 2.0), fade(skin.accent, [1.0, 0.62, 0.38, 0.2][i.min(3)]));
                x += each + 4.0;
            }
            let s = v.iter().map(|(a, n)| format!("{a} {}", number(*n))).collect::<Vec<_>>().join(", ");
            text.draw_fit(cv, &s, 20.0, baseline(low - 19.0, 19.0, 14.0), 14.0, Weight::Regular, skin.muted, wide);
        }
        What::Weather(place) => match live.feeds.weather(place) {
            Some(Some(f)) => {
                let days: Vec<_> = f.daily.iter().take(if wide > 330.0 { 6 } else { 4 }).collect();
                let each = wide / days.len().max(1) as f32;
                for (i, d) in days.iter().enumerate() {
                    let x = 20.0 + i as f32 * each;
                    let sun = matches!(d.code, 0..=2) && skin.ink != hex(0x15161a);
                    icon::draw(cv, weather::icon(d.code), x + 13.0, low - 66.0, 26.0, if sun { hex(0xffc34d) } else { skin.ink });
                    text.draw(cv, &weather::temp_text(d.max), x, baseline(low - 49.0, 30.0, 26.0), 26.0, Weight::Regular, skin.ink);
                    text.draw_fit(cv, &week_day(&d.date), x, baseline(low - 19.0, 19.0, 14.0), 14.0, Weight::Regular, skin.muted, each - 4.0);
                }
            }
            Some(None) => {
                lines(cv, text, t("lite.thread.board.no-weather"), (20.0, low - 42.0), 15.0, 20.0, skin.muted, wide, 2);
            }
            None => {}
        },
        What::Timer(min) => {
            let all = min * 60.0;
            let (left, on) = live.timer.filter(|x| x.0 == *min).map_or((all, false), |x| (x.1, x.2));
            let label = t(if on { "lite.thread.board.stop" } else { "lite.thread.board.start" });
            if rows > 1 {
                let (cx, cy) = (w / 2.0, (y + low - 40.0) / 2.0 + 2.0);
                let r = 70.0f32.min((low - 44.0 - y) / 2.0 - 8.0).min(w / 2.0 - 28.0);
                arc(cv, (cx, cy), r, 1.0, fade(skin.accent, 0.18));
                arc(cv, (cx, cy), r, (left / all) as f32, skin.accent);
                text.draw_center(cv, &clock(left), cx, baseline(cy - 22.0, 44.0, 40.0), 40.0, Weight::Light, skin.ink);
                let pw = text.width(label, 15.0, Weight::Medium) + 34.0;
                taps.push((pill(cv, text, label, (cx - pw / 2.0, low - 34.0), skin), Tap::Timer(*min)));
            } else {
                big(cv, text, &clock(left), 20.0, low - 90.0, 46.0, skin.ink, wide);
                taps.push((pill(cv, text, label, (20.0, low - 34.0), skin), Tap::Timer(*min)));
            }
        }
        _ => {}
    }
    taps
}

/// Whether `song` ("Song, Artist") is what plays now.
pub fn plays(playing: Option<&(String, bool)>, song: &str) -> bool {
    playing.is_some_and(|p| p.1 && same_song(&p.0, song))
}

pub fn same_song(title: &str, song: &str) -> bool {
    use lite_thread_core::words::plain;
    let name = plain(song.split(',').next().unwrap_or(song).trim());
    !name.is_empty() && plain(title).contains(&name)
}

fn arc(cv: &mut Canvas, (cx, cy): (f32, f32), r: f32, part: f32, color: Color) {
    let n = (part.clamp(0.0, 1.0) * 96.0).ceil() as usize;
    if n == 0 {
        return;
    }
    let mut b = PathBuilder::new();
    for i in 0..=n {
        let a = (i as f32 / n as f32 * part).mul_add(std::f32::consts::TAU, -std::f32::consts::FRAC_PI_2);
        let p = (cx + r * a.cos(), cy + r * a.sin());
        if i == 0 { b.move_to(p.0, p.1) } else { b.line_to(p.0, p.1) }
    }
    if let Some(p) = b.finish() {
        let mut paint = Paint { anti_alias: true, ..Default::default() };
        paint.set_color(color);
        cv.stroke_path(&p, &paint, &Stroke { width: 9.0, line_cap: LineCap::Round, ..Default::default() }, Transform::identity(), None);
    }
}

/// "2026-12-29" as the short name of its day.
fn week_day(date: &str) -> String {
    use chrono::Datelike;
    let Ok(d) = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d") else { return String::new() };
    t(["lite.thread.weekday.1", "lite.thread.weekday.2", "lite.thread.weekday.3", "lite.thread.weekday.4", "lite.thread.weekday.5", "lite.thread.weekday.6", "lite.thread.weekday.7"][d.weekday().num_days_from_monday() as usize]).chars().take(3).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_and_clocks() {
        assert_eq!((number(620.0), number(12_500.0), number(1234.0)), ("620".into(), "12\u{202f}500".into(), "1234".into()));
        assert!(number(3.5).starts_with('3') && number(3.5).ends_with("50"));
        assert_eq!((clock(1500.0), clock(59.2), clock(3725.0), clock(0.0)), ("25:00".into(), "1:00".into(), "1:02:05".into(), "0:00".into()));
    }

    #[test]
    fn a_song_is_known_by_its_name() {
        assert!(same_song("La cura (Remastered)", "La cura, Franco Battiato"));
        assert!(!same_song("Another", "La cura") && !same_song("Another", ""));
        assert!(!plays(Some(&("La cura".into(), false)), "La cura"));
    }

    #[test]
    fn three_looks() {
        for l in Look::ALL {
            assert_eq!(Look::of(l.id()), l);
        }
        assert_eq!((Look::of("?"), Look::Light.next()), (Look::Color, Look::Color));
    }
}
