//! `lite-studio --widgets`: the "Studio" desktop widget (LiteAura's
//! `widget.js`).
//!
//! * 2x2: the last projects, one line each; a small play button in the head
//!   for the last render;
//! * 4x2: the last render on the left (play or pause, its name, the time),
//!   the projects on the right. Without a render the list takes the card.
//!
//! A project opens in the window. The last render is the newest WAV under
//! `Music/Studio/`; it plays here, the window stays closed. Read again on
//! `refresh` (the window and the MCP tools send it) and `reload` (the layout
//! changed); the time moves only while it plays.

use std::time::{Duration, Instant};

use lite_audio::player::{Engine, Event, Item as PlayItem, State};
use lite_compat::Db;
use lite_core::widgets::{self as lw, Host, Item};
use lite_studio_core::files::{self, Entry};
use lite_studio_core::store;
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::canvas::{fill_circle, Canvas};
use lite_ui::icons::IconFn;
use lite_ui::tiny_skia::Color;
use lite_ui::widget::{self as wui, Art};
use lite_ui::{i18n, icon, inside, theme, Text, Weight, R};

use crate::{home, open_db, APP, USER};

fn ic_studio(cv: &mut Canvas, x: f32, y: f32, s: f32, c: Color) {
    icon::draw(cv, "ui/arranger", x, y, s, c);
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Open,
    Play,
    Project(usize),
}

/// A project's line: its id, name, length and tempo.
struct Project {
    id: String,
    name: String,
    sub: String,
}

struct Surf {
    id: Id,
    item: Item,
    w: f32,
    h: f32,
    hover: Option<Hit>,
    hits: Vec<(R, Hit)>,
}

struct Widgets {
    host: Host,
    text: Text,
    db: Option<Db>,
    projects: Vec<Project>,
    last: Option<Entry>,
    /// Its length in seconds, read from its header.
    length: f64,
    engine: Option<Engine>,
    playing: bool,
    position: f64,
    next: Instant,
    surfs: Vec<Surf>,
}

/// Seconds a WAV file lasts, from its first bytes.
fn wav_seconds(path: &std::path::Path) -> Option<f64> {
    use std::io::Read;
    let mut head = [0u8; 64];
    let n = std::fs::File::open(path).ok()?.read(&mut head).ok()?;
    if n < 44 || &head[..4] != b"RIFF" {
        return None;
    }
    let bytes_a_second = u32::from_le_bytes(head[28..32].try_into().ok()?);
    let size = std::fs::metadata(path).ok()?.len().saturating_sub(44);
    (bytes_a_second > 0).then(|| size as f64 / bytes_a_second as f64)
}

/// "3:05".
fn length(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

impl Widgets {
    fn load(&mut self) {
        if self.db.is_none() {
            self.db = open_db();
        }
        let rows = self.db.as_ref().and_then(|db| store::list_arrangements(db, USER).ok()).unwrap_or_default();
        self.projects = rows
            .into_iter()
            .take(6)
            .map(|r| Project { sub: format!("{} \u{b7} {} BPM", length(r.3 * 60.0 / r.2.max(1.0)), r.2.round()), name: if r.1.is_empty() { i18n::t("plugin.studio.widget.untitled").into() } else { r.1 }, id: r.0 })
            .collect();
        let last = files::library(&home()).into_iter().find(|e| e.path.starts_with("Music/Studio/"));
        if last != self.last {
            self.stop();
            self.length = last.as_ref().and_then(|e| wav_seconds(&home().join(&e.path))).unwrap_or(0.0);
            self.last = last;
        }
    }

    fn stop(&mut self) {
        // The engine and its thread go with the sound.
        self.engine = None;
        self.playing = false;
        self.position = 0.0;
    }

    fn toggle(&mut self) {
        let Some(e) = &self.last else { return };
        let path = home().join(&e.path);
        let engine = self.engine.get_or_insert_with(|| Engine::start(lite_audio::Spec::from_env()));
        match engine.status().state {
            State::Playing | State::Loading => engine.pause(),
            State::Paused => engine.resume(),
            State::Idle => engine.play(PlayItem::file("last", path), 0.0, false),
        }
        self.playing = !self.playing;
        self.next = Instant::now();
    }

    fn mark_all(&mut self, cx: &mut Cx<Self>) {
        for s in &self.surfs {
            cx.mark(s.id);
        }
    }

    fn sync(&mut self, cx: &mut Cx<Self>) {
        self.host.sync(cx, APP);
        if self.host.shown.is_empty() {
            cx.quit();
            return;
        }
        self.surfs.retain(|s| self.host.item(s.id).is_some());
        for (id, item) in &self.host.shown {
            match self.surfs.iter_mut().find(|s| s.id == *id) {
                Some(s) => s.item = item.clone(),
                None => self.surfs.push(Surf { id: *id, item: item.clone(), w: 0.0, h: 0.0, hover: None, hits: Vec::new() }),
            }
        }
        for i in 0..self.surfs.len() {
            self.layout(i);
        }
    }

    /// Where everything goes: made with the size and the data, not while
    /// painting.
    fn layout(&mut self, i: usize) {
        let (w, h, wide) = (self.surfs[i].w, self.surfs[i].h, self.surfs[i].item.w >= 4);
        let mut hits = Vec::new();
        if w > 0.0 {
            let f = lw::FRAME as f32;
            let b = wui::body((f, f, w - 2.0 * f, h - 2.0 * f));
            hits.push(((b.0, b.1 - 4.0, b.2 - if wide { 0.0 } else { 28.0 }, wui::HEAD_H + 8.0), Hit::Open));
            let top = b.1 + wui::HEAD_H + wui::GAP;
            let mut area = (b.0, top, b.2, (b.1 + b.3 - top).max(0.0));
            if self.last.is_some() {
                if wide {
                    let half = (b.2 * 0.42).round();
                    let d = wui::ACTION;
                    hits.push(((b.0 + (half - d) / 2.0, area.1, d, d), Hit::Play));
                    area = (b.0 + half + 14.0, area.1, b.2 - half - 14.0, area.3);
                } else {
                    hits.push(((b.0 + b.2 - 24.0, b.1 - 5.0, 26.0, 26.0), Hit::Play));
                }
            }
            if self.projects.is_empty() {
                hits.push((area, Hit::Open));
            } else {
                let n = wui::fit_rows(self.projects.iter().map(|_| wui::ROW_H), wui::ROW_GAP, area.3);
                for k in 0..n {
                    hits.push(((area.0, area.1 + k as f32 * (wui::ROW_H + wui::ROW_GAP), area.2, wui::ROW_H), Hit::Project(k)));
                }
            }
        }
        self.surfs[i].hits = hits;
    }

    fn hit_at(&self, i: usize, x: f32, y: f32) -> Option<Hit> {
        self.surfs[i].hits.iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }

    fn paint_surf(&mut self, i: usize, cv: &mut Canvas) {
        let th = theme::current();
        cv.fill(Color::TRANSPARENT);
        let card = lw::paint_card(cv, self.surfs[i].w, self.surfs[i].h);
        let b = wui::body(card);
        let (hover, wide) = (self.surfs[i].hover, self.surfs[i].item.w >= 4);
        let label = wui::upper(i18n::t("plugin.studio.widget.title"));
        wui::head(cv, &mut self.text, b, Some(ic_studio as IconFn), &label, "", hover == Some(Hit::Open));
        let hits = self.surfs[i].hits.clone();
        for (r, h) in &hits {
            let on = hover == Some(*h);
            match h {
                Hit::Play => {
                    let (cx, cy) = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
                    let glyph = if self.playing { "ui/pause" } else { "ui/play" };
                    if !wide {
                        fill_circle(cv, cx, cy, 11.0 * if on { 1.08 } else { 1.0 }, th.color("palette.accent"));
                        icon::draw(cv, glyph, cx, cy, 11.0, th.color("palette.on_accent"));
                        continue;
                    }
                    fill_circle(cv, cx, cy, r.2 / 2.0 * if on { 1.04 } else { 1.0 }, th.color("palette.accent"));
                    icon::draw(cv, glyph, cx, cy, 22.0, th.color("palette.on_accent"));
                    let w = (b.2 * 0.42).round();
                    let name = self.last.as_ref().map_or("", |e| e.name.trim_end_matches(".wav"));
                    let y = r.1 + r.3 + 18.0;
                    let tw = self.text.width(name, 13.0, Weight::Medium).min(w);
                    self.text.draw_fit(cv, name, b.0 + (w - tw) / 2.0, y, 13.0, Weight::Medium, th.color("palette.text"), w);
                    let time = if self.playing || self.position > 0.0 { format!("{} / {}", length(self.position), length(self.length)) } else { length(self.length) };
                    self.text.draw_center(cv, &time, b.0 + w / 2.0, y + 16.0, 11.5, Weight::Regular, th.color("palette.muted"));
                    if y + 24.0 < b.1 + b.3 {
                        wui::meter(cv, (b.0 + 8.0, y + 24.0, w - 16.0, 4.0), (self.position / self.length.max(0.1)) as f32);
                    }
                }
                Hit::Project(k) => {
                    if let Some(p) = self.projects.get(*k) {
                        wui::row(cv, &mut self.text, *r, Some(Art::Icon(ic_studio, None)), &p.name, &p.sub, 0.0, if on { 1.0 } else { 0.0 });
                    }
                }
                Hit::Open if r.1 > b.1 + 2.0 => {
                    let e = wui::empty_layout(&self.text, *r, Some(i18n::t("plugin.studio.widget.open")));
                    wui::empty(cv, &mut self.text, &e, ic_studio, i18n::t("plugin.studio.widget.empty"), Some(i18n::t("plugin.studio.widget.open")), on);
                }
                Hit::Open => {}
            }
        }
    }
}

impl App for Widgets {
    fn paint(&mut self, id: Id, cv: &mut Canvas) {
        if let Some(i) = self.surfs.iter().position(|s| s.id == id) {
            self.paint_surf(i, cv);
        }
    }

    fn configured(&mut self, cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {
        let Some(i) = self.surfs.iter().position(|s| s.id == id) else { return };
        (self.surfs[i].w, self.surfs[i].h) = (w as f32, h as f32);
        self.layout(i);
        cx.mark(id);
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        let Some(i) = self.surfs.iter().position(|s| s.id == id) else { return };
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                let h = self.hit_at(i, x, y);
                if self.surfs[i].hover != h {
                    self.surfs[i].hover = h;
                    cx.mark(id);
                }
            }
            Pointer::Leave => {
                if self.surfs[i].hover.take().is_some() {
                    cx.mark(id);
                }
            }
            Pointer::Release { button: BTN_LEFT, x, y } => match self.hit_at(i, x, y) {
                Some(Hit::Open) => lw::open_app(APP, None),
                Some(Hit::Play) => {
                    self.toggle();
                    self.mark_all(cx);
                }
                Some(Hit::Project(k)) => {
                    if let Some(p) = self.projects.get(k) {
                        lw::open_app(APP, Some(&format!("open {}", p.id)));
                    }
                }
                None => {}
            },
            _ => {}
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        match msg {
            "reload" => {
                self.load();
                self.sync(cx);
                self.mark_all(cx);
            }
            "refresh" => {
                self.load();
                for i in 0..self.surfs.len() {
                    self.layout(i);
                }
                self.mark_all(cx);
            }
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let Some(e) = &self.engine else { return };
        let events = e.events();
        if events.iter().any(|e| matches!(e, Event::Ended { .. } | Event::Error { .. })) {
            self.stop();
            return self.mark_all(cx);
        }
        if self.playing && Instant::now() >= self.next {
            self.next = Instant::now() + Duration::from_millis(500);
            self.position = e.status().position;
            self.mark_all(cx);
        }
    }

    fn wake_in(&self) -> Option<Duration> {
        self.playing.then(|| self.next.saturating_duration_since(Instant::now()) + Duration::from_millis(2))
    }

    fn fds(&self) -> Vec<std::os::fd::BorrowedFd<'_>> {
        self.engine.as_ref().map(|e| vec![e.fd()]).unwrap_or_default()
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.mark_all(cx);
    }
}

pub fn run() {
    if app::send(&lw::bus_name(APP), "reload") {
        return;
    }
    app::run(&lw::bus_name(APP), move |cx: &mut Cx<Widgets>| {
        let mut w = Widgets {
            host: Host::default(),
            text: Text::new(),
            db: None,
            projects: Vec::new(),
            last: None,
            length: 0.0,
            engine: None,
            playing: false,
            position: 0.0,
            next: Instant::now(),
            surfs: Vec::new(),
        };
        w.load();
        w.sync(cx);
        w
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_come_from_the_header() {
        let p = std::env::temp_dir().join(format!("lite-studio-widget-{}.wav", std::process::id()));
        std::fs::write(&p, lite_studio_core::wav::encode_wav_bits(&[vec![0.0; 44_100], vec![0.0; 44_100]], 44_100, 16)).unwrap();
        assert!((wav_seconds(&p).unwrap() - 1.0).abs() < 0.01);
        std::fs::remove_file(p).unwrap();
        assert_eq!([length(0.0), length(185.4)], ["0:00", "3:05"]);
    }
}
