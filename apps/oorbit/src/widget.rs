//! `lite-oorbit --widgets`: the desktop widget "play" (LiteAura's `widget.js`
//! and `widget.css`): the planet on its night sky with a ring and a moon, in
//! the colors of its climate, the glow in the era's accent.
//!
//! - 2x2: the planet, the era and the play button;
//! - 4x2: the capital's name, the era, the population, "Era n of 10" and a bar
//!   towards the next era on the left; the planet with the button on the right.
//!
//! No engine and no GPU: tiny-skia draws it once, and again when the planet
//! changed. The planet's file is read every two minutes and on `refresh`,
//! advanced to now in memory and never written.

use std::time::{Duration, Instant};

use lite_core::widgets::{self as dw, Host};
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::canvas::{fill_circle, fill_rrect, paint, round_corners};
use lite_ui::color::fade;
use lite_ui::tiny_skia::{Color, FillRule, GradientStop, LinearGradient, PathBuilder, Pixmap, PixmapPaint, Point, RadialGradient, Rect, Shader, SpreadMode, Stroke, Transform};
use lite_ui::{i18n, icon, rgba, theme, Canvas, Text, Weight, R};
use serde_json::Value;

use crate::routes;
use crate::store::{catalog, Store};
use crate::APP;

const REFRESH: Duration = Duration::from_secs(120);

fn w(key: &str) -> &'static str {
    i18n::tn("plugin.oorbit.widget", key)
}

/// What the widget shows of a planet.
#[derive(Clone, PartialEq, Debug)]
struct Info {
    era: String,
    number: u64,
    /// Every era is done: no bar.
    last: bool,
    progress: f32,
    population: u64,
    capital: String,
    climate: String,
    event: bool,
}

#[derive(Clone, PartialEq, Debug)]
enum Shown {
    Unfounded,
    Unavailable,
    Planet(Info),
}

impl Info {
    fn of(view: &Value) -> Info {
        let planet = &view["planet"];
        let era = &view["era"];
        let known: Vec<&str> = planet["known"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let requires: Vec<&str> = era["requires"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let monument = era["monument"].as_str();
        let standing = monument.is_some_and(|m| {
            view["buildings"].as_array().into_iter().flatten().any(|b| b["id"] == m && b["status"] == "monument_done")
        });
        let done = requires.iter().filter(|r| known.contains(r)).count() + standing as usize;
        let total = requires.len() + monument.is_some() as usize;
        let last = planet["eras_done"].as_bool().unwrap_or(false);
        Info {
            era: era["id"].as_str().unwrap_or("").to_string(),
            number: era["number"].as_u64().or(planet["era"].as_u64()).unwrap_or(1),
            last,
            progress: if last { 1.0 } else if total > 0 { done as f32 / total as f32 } else { 0.0 },
            population: planet["population"].as_f64().unwrap_or(0.0).max(0.0).round() as u64,
            capital: view["cities"][0]["name"].as_str().unwrap_or("").trim().to_string(),
            climate: planet["climate"].as_str().unwrap_or("temperate").to_string(),
            event: !view["event"].is_null() || !planet["pending_event"].is_null(),
        }
    }
}

fn load(store: &Store) -> Shown {
    match routes::peek(store) {
        Ok(None) => Shown::Unfounded,
        Ok(Some(view)) => Shown::Planet(Info::of(&view)),
        Err(e) => {
            eprintln!("{APP}: {e}");
            Shown::Unavailable
        }
    }
}

struct Widgets {
    store: Store,
    host: Host,
    shown: Shown,
    text: Text,
    next: Instant,
    hover: Option<Id>,
}

impl Widgets {
    fn repaint(&mut self, cx: &mut Cx<Self>) {
        for (id, _) in &self.host.shown {
            cx.mark(*id);
        }
    }

    fn reload(&mut self, cx: &mut Cx<Self>) {
        self.next = Instant::now() + REFRESH;
        let shown = load(&self.store);
        if shown != self.shown {
            self.shown = shown;
            self.repaint(cx);
        }
    }
}

fn hex(v: u32) -> Color {
    Color::from_rgba8((v >> 16) as u8, (v >> 8) as u8, v as u8, 255)
}

/// A radial gradient filling an ellipse or a rectangle.
fn radial(center: (f32, f32), radius: f32, stops: &[(f32, Color)]) -> Option<Shader<'static>> {
    let stops = stops.iter().map(|(at, c)| GradientStop::new(*at, *c)).collect();
    let c = Point::from_xy(center.0, center.1);
    RadialGradient::new(c, c, radius, stops, SpreadMode::Pad, Transform::identity())
}

fn oval(cv: &mut Canvas, cx: f32, cy: f32, rx: f32, ry: f32, shader: Shader<'static>) {
    let Some(path) = Rect::from_xywh(cx - rx, cy - ry, 2.0 * rx, 2.0 * ry).and_then(PathBuilder::from_oval) else { return };
    let mut p = paint(Color::BLACK);
    p.shader = shader;
    cv.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
}

/// Sea, deep sea and the two colors of the land, by climate.
fn climate(name: &str) -> [Color; 4] {
    match name {
        "arid" => [0x4b8fb8, 0x29557a, 0xd7b26a, 0xc98f52],
        "frozen" => [0x5f8fb8, 0x34587e, 0xe8f1f7, 0xbcd4e4],
        "oceanic" => [0x2f8fc0, 0x1a4f80, 0x5fbf8f, 0x8fd6a0],
        _ => [0x3f7fc4, 0x23497e, 0x6fbf73, 0x9bcf6a],
    }
    .map(hex)
}

/// The era's accent (the game's: marble, bronze, lamplight, neon).
fn glow(era: &str) -> Color {
    hex(match era {
        "agricultural" => 0xc8e08a,
        "bronze" => 0xe0a060,
        "classical" => 0xf0e6d0,
        "medieval" => 0xc0a0ff,
        "renaissance" => 0xffd27a,
        "industrial" => 0xff9a6a,
        "electric" => 0xffe96a,
        "neon" => 0xff4fd8,
        "orbital" => 0xffffff,
        _ => 0x8fb7ff,
    })
}

const STARS: [(f32, f32, f32, f32); 8] = [
    (0.12, 0.18, 1.0, 1.0),
    (0.28, 0.62, 1.0, 0.8),
    (0.44, 0.12, 1.5, 1.0),
    (0.63, 0.30, 1.0, 0.7),
    (0.82, 0.14, 1.0, 1.0),
    (0.91, 0.48, 1.5, 0.85),
    (0.07, 0.78, 1.0, 0.6),
    (0.55, 0.80, 1.0, 0.6),
];

/// Land on the disc: center and half sizes as shares of its side, second color.
const LAND: [(f32, f32, f32, f32, bool); 5] = [
    (0.30, 0.38, 0.17, 0.13, false),
    (0.62, 0.30, 0.11, 0.16, true),
    (0.58, 0.66, 0.145, 0.10, false),
    (0.22, 0.70, 0.075, 0.06, true),
    (0.80, 0.52, 0.06, 0.05, false),
];

/// The sky, the planet (center, diameter) with its ring and moon in card `r`.
fn planet_art(cv: &mut Canvas, r: R, at: (f32, f32), d: f32, colors: [Color; 4], glow: Color) {
    let sky = [(0.0, hex(0x3b3a7a)), (0.45, hex(0x1d1c48)), (1.0, hex(0x0d0c26))];
    if let (Some(s), Some(rect)) = (radial((r.0 + r.2 * 0.7, r.1 + r.3 * 0.1), r.2.max(r.3) * 1.05, &sky), Rect::from_xywh(r.0, r.1, r.2, r.3)) {
        let mut p = paint(Color::BLACK);
        p.shader = s;
        cv.fill_rect(rect, &p, Transform::identity(), None);
    }
    for (x, y, s, a) in STARS {
        fill_circle(cv, r.0 + x * r.2, r.1 + y * r.3, s * 0.7, rgba(255, 255, 255, a));
    }
    let (cx, cy) = at;
    let rad = d / 2.0;
    if let Some(s) = radial(at, rad + 26.0, &[(0.0, fade(glow, 0.45)), (rad / (rad + 26.0), fade(glow, 0.36)), (1.0, fade(glow, 0.0))]) {
        oval(cv, cx, cy, rad + 26.0, rad + 26.0, s);
    }
    if let Some(s) = radial((cx - 0.15 * d, cy - 0.18 * d), 0.85 * d, &[(0.0, colors[0]), (0.75, colors[1]), (1.0, colors[1])]) {
        oval(cv, cx, cy, rad, rad, s);
    }
    for (x, y, hw, hh, second) in LAND {
        // Every patch stays inside the disc, so it needs no mask.
        let c = colors[if second { 3 } else { 2 }];
        oval(cv, cx + (x - 0.5) * d, cy + (y - 0.5) * d, hw * d, hh * d, Shader::SolidColor(c));
    }
    if let Some(s) = radial((cx - 0.2 * d, cy - 0.24 * d), 0.42 * d, &[(0.0, rgba(255, 255, 255, 0.28)), (1.0, rgba(255, 255, 255, 0.0))]) {
        oval(cv, cx, cy, rad, rad, s);
    }
    if let Some(s) = radial((cx + 0.28 * d, cy + 0.32 * d), 0.75 * d, &[(0.0, rgba(5, 6, 30, 0.55)), (1.0, rgba(5, 6, 30, 0.0))]) {
        oval(cv, cx, cy, rad, rad, s);
    }
    // The ring: the front half of a tilted ellipse.
    let (rx, ry) = (d * 0.78, d * 0.78 / 3.4);
    let mut pb = PathBuilder::new();
    const K: f32 = 0.552_284_8;
    pb.move_to(rx, 0.0);
    pb.cubic_to(rx, ry * K, rx * K, ry, 0.0, ry);
    pb.cubic_to(-rx * K, ry, -rx, ry * K, -rx, 0.0);
    if let Some(path) = pb.finish() {
        let t = Transform::from_translate(cx, cy).pre_rotate(-14.0);
        cv.stroke_path(&path, &paint(fade(glow, 0.56)), &Stroke { width: 1.5, ..Stroke::default() }, t, None);
    }
    let m = (0.06 * r.3).max(8.0) / 2.0;
    let (mx, my) = (cx + d * 0.6, r.1 + r.3 * 0.15);
    if let Some(s) = radial((mx - 0.3 * m, my - 0.3 * m), 2.0 * m, &[(0.0, hex(0xfdf6e3)), (1.0, hex(0xb9b0a0))]) {
        oval(cv, mx, my, m, m, s);
    }
}

fn scrim(cv: &mut Canvas, r: R, from: (f32, f32), to: (f32, f32), stops: &[(f32, f32)]) {
    let stops = stops.iter().map(|(at, a)| GradientStop::new(*at, rgba(5, 5, 25, *a))).collect();
    let (Some(s), Some(rect)) = (
        LinearGradient::new(Point::from_xy(from.0, from.1), Point::from_xy(to.0, to.1), stops, SpreadMode::Pad, Transform::identity()),
        Rect::from_xywh(r.0, r.1, r.2, r.3),
    ) else {
        return;
    };
    let mut p = paint(Color::BLACK);
    p.shader = s;
    cv.fill_rect(rect, &p, Transform::identity(), None);
}

impl Widgets {
    fn draw(&mut self, cv: &mut Canvas, r: R, wide: bool, hover: bool) {
        let white = |a: f32| rgba(255, 255, 255, a);
        let info = match &self.shown {
            Shown::Planet(i) => Some(i),
            _ => None,
        };
        let accent = glow(info.map_or("", |i| &i.era));
        let colors = climate(info.map_or("temperate", |i| &i.climate));
        let (at, d) = if wide {
            ((r.0 + r.2 * 0.74, r.1 + r.3 * 0.5), r.3 * 0.76)
        } else {
            ((r.0 + r.2 * 0.5, r.1 + r.3 * 0.36), r.3 * 0.56)
        };
        planet_art(cv, r, at, d, colors, accent);
        let sub = match &self.shown {
            Shown::Unfounded => w("found").to_string(),
            Shown::Unavailable => w("unavailable").to_string(),
            Shown::Planet(i) => i18n::t(&format!("plugin.oorbit.widget.era.{}", i.era)).to_string(),
        };
        let (bx, by, side);
        if wide {
            scrim(cv, r, (r.0, r.1), (r.0 + r.2, r.1), &[(0.0, 0.72), (0.55, 0.35), (0.8, 0.0)]);
            let (x, max) = (r.0 + 16.0, r.2 * 0.5);
            let bar = info.is_some_and(|i| !i.last);
            let h = if info.is_some() { 24.0 + theme::line(19.0) + theme::line(17.0) + 19.0 + if bar { 14.0 } else { 0.0 } } else { 24.0 + theme::line(19.0) };
            let mut y = r.1 + (r.3 - h) / 2.0;
            let title = info.map(|i| i.capital.as_str()).filter(|c| !c.is_empty()).unwrap_or_else(|| w("title"));
            self.text.draw_fit(cv, title, x, y + 18.0, 19.0, Weight::Medium, white(1.0), max);
            self.text.draw_fit(cv, &sub, x, y + 19.0 + theme::line(19.0), 13.5, Weight::Regular, white(0.85), max);
            y += 24.0 + theme::line(19.0);
            if let Some(i) = info {
                let pop = i18n::tf("plugin.oorbit.widget.population", &[("n", &grouped(i.population))]);
                let of = i18n::tf("plugin.oorbit.widget.eraOf", &[("n", &i.number.to_string()), ("total", &catalog().eras.len().to_string())]);
                self.text.draw_fit(cv, &pop, x, y + 14.0, 12.0, Weight::Regular, white(0.78), max);
                self.text.draw_fit(cv, &of, x, y + 14.0 + theme::line(17.0), 12.0, Weight::Regular, white(0.78), max);
                if bar {
                    let bw = max.min(260.0);
                    let by = y + 24.0 + theme::line(17.0);
                    fill_rrect(cv, x, by, bw, 5.0, 2.5, white(0.22));
                    if i.progress > 0.0 {
                        fill_rrect(cv, x, by, (bw * i.progress).max(5.0), 5.0, 2.5, accent);
                    }
                }
            }
            (bx, by, side) = (at.0, at.1, 52.0);
        } else {
            scrim(cv, r, (r.0, r.1 + r.3 * 0.45), (r.0, r.1 + r.3), &[(0.0, 0.0), (0.6, 0.78), (1.0, 0.78)]);
            let (x, y) = (r.0 + 12.0, r.1 + r.3 - 14.0);
            let max = r.2 - 12.0 - 10.0 - 44.0 - 8.0;
            self.text.draw_fit(cv, w("title"), x, y - theme::line(18.0), 14.5, Weight::Medium, white(1.0), max);
            self.text.draw_fit(cv, &sub, x, y, 12.5, Weight::Regular, white(0.85), max);
            (bx, by, side) = (r.0 + r.2 - 10.0 - 22.0, r.1 + r.3 - 10.0 - 22.0, 44.0);
        }
        let t = theme::current();
        let grow = if hover { 1.05 } else { 1.0 };
        fill_circle(cv, bx, by + 2.0, side / 2.0 * grow + 2.0, rgba(0, 0, 0, 0.25));
        fill_circle(cv, bx, by, side / 2.0 * grow, t.color("palette.accent"));
        icon::draw(cv, "ui/play", bx + 1.0, by, side * 0.42, t.color("control.button_text"));
        if info.is_some_and(|i| i.event) {
            let (ex, ey) = (if wide { r.0 + 19.0 } else { r.0 + r.2 - 17.0 }, r.1 + 17.0);
            fill_circle(cv, ex, ey, 8.0, rgba(255, 207, 90, 0.3));
            fill_circle(cv, ex, ey, 5.0, hex(0xffcf5a));
        }
    }
}

/// 1234567 as "1 234 567" with narrow spaces.
fn grouped(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push('\u{a0}');
        }
        out.push(c);
    }
    out
}

impl App for Widgets {
    fn paint(&mut self, id: Id, cv: &mut Canvas) {
        let Some(wide) = self.host.item(id).map(|i| i.w >= 4) else { return };
        let r = dw::paint_card(cv, cv.width() as f32, cv.height() as f32);
        let hover = self.hover == Some(id);
        // The picture fills the card and takes the card's corners.
        let s = cv.scale();
        let Some(mut pm) = Pixmap::new((r.2 * s).round() as u32, (r.3 * s).round() as u32) else { return };
        self.draw(&mut Canvas::scaled(pm.as_mut(), 0, 0, r.2 as u32, r.3 as u32, s), (0.0, 0.0, r.2, r.3), wide, hover);
        round_corners(&mut pm, theme::current().num("widget.radius") * s);
        cv.draw_device_pixmap(r.0, r.1, pm.as_ref(), &PixmapPaint::default());
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        let over = match ev {
            Pointer::Leave => None,
            Pointer::Press { button: BTN_LEFT, .. } => {
                dw::open_app(APP, None);
                return;
            }
            _ => Some(id),
        };
        if over != self.hover {
            for i in [over, self.hover].into_iter().flatten() {
                cx.mark(i);
            }
            self.hover = over;
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        match msg {
            "reload" => {
                for id in self.host.sync(cx, APP) {
                    cx.mark(id);
                }
                if self.host.shown.is_empty() {
                    cx.quit();
                }
            }
            "refresh" => self.reload(cx),
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        if Instant::now() >= self.next {
            self.reload(cx);
        }
    }

    fn wake_in(&self) -> Option<Duration> {
        Some(self.next.saturating_duration_since(Instant::now()))
    }
}

pub fn run() {
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    app::run(&dw::bus_name(APP), |cx: &mut Cx<Widgets>| {
        let store = Store::user();
        let shown = load(&store);
        let mut a = Widgets { store, host: Host::default(), shown, text: Text::new(), next: Instant::now() + REFRESH, hover: None };
        a.host.sync(cx, APP);
        if a.host.shown.is_empty() {
            cx.quit();
        }
        a
    });
}
