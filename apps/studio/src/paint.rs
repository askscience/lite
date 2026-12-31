//! What the items of the views look like, and the parts drawn from the
//! project: clips with their notes or waveform, automation, steps, the piano
//! roll, patches. Everything is painted from the lists the layout made; a
//! playhead or a meter repaints only its own strip.

use std::rc::Rc;

use lite_studio_core::edit::{self, Sketch};
use lite_studio_core::engine::{rhythm_hits, ArrangementClip, NoteOverride, TrackConfig, VoiceConfig};
use lite_ui::button::{Button, ButtonKind, IconButton, KEY_REACH};
use lite_ui::menu::Select;
use lite_ui::canvas::{self, fill_circle, fill_rect, fill_rrect, Canvas};
use lite_ui::color::{fade, mix, rgba};
use lite_ui::dial::{self, Dial};
use lite_ui::fader::{self, Meter};
use lite_ui::panes::{self, Frame as PaneFrame};
use lite_ui::parts;
use lite_ui::pianoroll::{Note, PianoRoll};
use lite_ui::text::Text;
use lite_ui::tiny_skia::{Color, LineCap, PathBuilder, Stroke, Transform};
use lite_ui::{data, feedback, glass, icon, theme, timeline, widgets, Weight, R};

use crate::params::number;
use crate::ui::*;
use crate::{Drag, Pane, Preview, Sel, Studio, BAR, FOOTER, V, VIEWS};

/// LiteAura's track colors.
pub fn track_color(i: u32) -> Color {
    const C: [(u8, u8, u8); 8] = [(255, 93, 93), (255, 180, 84), (240, 205, 60), (110, 220, 130), (87, 200, 245), (122, 162, 255), (190, 140, 255), (255, 143, 216)];
    let (r, g, b) = C[i as usize % C.len()];
    rgba(r, g, b, 1.0)
}

/// The colors of what makes a sound, from [`DEVICE`] up: one for each effect
/// and each part of an instrument, the same wherever its knobs are.
pub const DEVICE: u32 = 1000;

/// What is written on a color, on the board.
const DARK: u32 = 0x15161a;

/// A device's color by the name of its effect or group of knobs.
pub fn device(name: &str) -> u32 {
    DEVICE + match name {
        "Filter" | "filter" => 0,
        "eq" => 1,
        "Drum" | "Drive" | "distortion" => 2,
        "bitcrush" => 3,
        "compressor" => 4,
        "delay" => 5,
        "reverb" => 6,
        "chorus" => 7,
        "phaser" => 8,
        "Oscillator" | "Sampler" => 9,
        "Envelope" => 10,
        "LFO" => 11,
        "macro" => 12,
        "gate" | "MIDI" => 14,
        "deesser" => 15,
        "convolution" => 16,
        _ => 13,
    }
}

/// A card's dot: a track's color or a device's.
pub fn dot_color(i: u32) -> Color {
    const C: [(u8, u8, u8); 17] = [
        (87, 200, 245),
        (64, 214, 190),
        (255, 93, 93),
        (255, 134, 72),
        (240, 205, 60),
        (110, 150, 255),
        (176, 128, 255),
        (255, 130, 205),
        (96, 214, 120),
        (255, 180, 84),
        (176, 220, 84),
        (226, 116, 240),
        (150, 160, 255),
        (165, 172, 190),
        (240, 160, 130),
        (120, 215, 235),
        (200, 150, 230),
    ];
    let Some(n) = i.checked_sub(DEVICE) else { return track_color(i) };
    let (r, g, b) = C[n as usize % C.len()];
    rgba(r, g, b, 1.0)
}

fn tone(t: Tone) -> Color {
    theme::current().color(match t {
        Tone::Fg => "palette.text",
        Tone::Muted => "palette.muted",
        Tone::Accent => "palette.accent",
        Tone::Danger => "palette.danger",
    })
}

/// A knob's position on its dial: frequencies turn by octaves.
pub fn dial_of(spec: &crate::params::Spec, value: f64) -> Dial {
    let f = |v: f64| if spec.log { v.max(spec.min).ln() as f32 } else { v as f32 };
    let mut d = Dial::new(f(spec.min), f(spec.max), if spec.log { 0.0 } else { spec.step as f32 }, f(spec.rest));
    d.set(f(value));
    d
}

impl Studio {
    pub fn paint_all(&self, cv: &mut Canvas) {
        let th = theme::current();
        glass::fill_window(cv, th.color("palette.panel"));
        let body: R = (0.0, BAR, self.w, (self.h - BAR - FOOTER).max(0.0));
        if self.panes.is_stacked() {
            match self.panes.frame(self.w) {
                PaneFrame::Still(p) => self.paint_pane(cv, p),
                PaneFrame::Slide { under, over, dx } => {
                    self.paint_pane(cv, under);
                    panes::edge(cv, body, dx);
                    cv.shifted(dx, 0.0, |cv| {
                        fill_rect(cv, body.0, body.1, body.2, body.3, th.color("palette.panel"));
                        self.paint_pane(cv, over);
                    });
                }
            }
        } else {
            self.paint_pane(cv, Pane::Body);
            self.paint_pane(cv, Pane::Detail);
            if self.browser_open {
                let a = self.view(V::Browser).area;
                let r = (a.0, 0.0, a.2, a.1 + a.3);
                fill_rect(cv, r.0, r.1, r.2, r.3, th.color("palette.panel"));
                parts::side_ground(cv, r);
                self.paint_pane(cv, Pane::Browser);
            }
        }
        self.paint_keys(cv);
        self.paint_footer(cv);
        self.paint_bar(cv);
        self.paint_over(cv);
    }

    fn paint_keys(&self, cv: &mut Canvas) {
        let v = self.view(V::Piano);
        let a = v.area;
        if !v.is_shown() || !cv.visible(a.0, a.1, a.2, a.3) {
            return;
        }
        let th = theme::current();
        fill_rect(cv, a.0, a.1, a.2, a.3, th.color("palette.panel"));
        parts::side_ground(cv, a);
        fill_rect(cv, a.0, a.1, a.2, 1.0, th.color("control.separator"));
        v.paint(cv, |cv, i| {
            let mut text = self.text.borrow_mut();
            self.paint_item(cv, &mut text, i);
        });
    }

    fn paint_bar(&self, cv: &mut Canvas) {
        let mut text = self.text.borrow_mut();
        for i in &self.bar_items {
            let reach = if matches!(i.kind, Kind::Play) { KEY_REACH } else { 4.0 };
            if reach == KEY_REACH {
                // The shadow of the key button falls on what scrolls above the footer.
                let y = i.r.1 - reach;
                lite_ui::slide::fixed(cv, (0.0, y, self.w, (self.h - FOOTER - y).max(0.0)), false);
            }
            if cv.visible(i.r.0 - reach, i.r.1 - reach, i.r.2 + 2.0 * reach, i.r.3 + 2.0 * reach) {
                match &i.kind {
                    Kind::Text { weight: Weight::Mono, .. } => self.paint_time(cv, &mut text, i.r),
                    Kind::LoadBar => self.paint_load(cv, &mut text, i.r),
                    _ => self.paint_item(cv, &mut text, i),
                }
            }
        }
        let pages = self.pages();
        self.top.paint(cv, &mut text, &self.fill(&pages), None, false, |h| self.fx.get(h), self.fx.get(Hit::More));
    }

    /// Bar, beat and sixteenth, and the time: with a dot on the beat.
    fn paint_time(&self, cv: &mut Canvas, text: &mut Text, r: R) {
        let th = theme::current();
        let cy = r.1 + r.3 / 2.0;
        let c = match self.shown.beat {
            Some(true) => th.color("palette.accent"),
            Some(false) => th.color("palette.muted"),
            None => fade(th.color("palette.muted"), 0.3),
        };
        fill_circle(cv, r.0 + 5.0, cy, 3.5, c);
        let (bars, time) = self.shown.time.split_once(' ').unwrap_or((&self.shown.time, ""));
        text.draw(cv, bars, r.0 + 14.0, cy - 1.0, 12.0, Weight::Mono, th.color("palette.text"));
        text.draw(cv, time, r.0 + 14.0, cy + 12.0, 10.0, Weight::Mono, th.color("palette.muted"));
    }

    /// The audio load: how much of the time there is the engine takes.
    fn paint_load(&self, cv: &mut Canvas, text: &mut Text, r: R) {
        let th = theme::current();
        let load = self.shown.load as f32 / 100.0;
        let c = if load > 0.85 { th.color("palette.danger") } else if load > 0.6 { th.color("control.warn") } else { th.color("palette.muted") };
        let cy = r.1 + r.3 / 2.0;
        text.draw_center(cv, &format!("{} %", self.shown.load), r.0 + r.2 / 2.0, cy + 1.0, 10.5, Weight::Mono, c);
        feedback::progress(cv, (r.0 + 4.0, cy + 6.0, r.2 - 8.0, 3.0), load.clamp(0.0, 1.0), load <= 0.0);
    }

    fn paint_footer(&self, cv: &mut Canvas) {
        let y = self.h - FOOTER;
        if !cv.visible(0.0, y, self.w, FOOTER) {
            return;
        }
        let th = theme::current();
        let muted = th.color("palette.muted");
        let mut text = self.text.borrow_mut();
        parts::side_ground(cv, (0.0, y, self.w, FOOTER));
        if self.compact() {
            return;
        }
        const SIZE: f32 = parts::SMALL;
        let base = lite_ui::text::baseline(y, FOOTER, SIZE);
        let status = self.status();
        let sw = text.width(&status, SIZE, Weight::Regular);
        let right = self.w - 18.0;
        fill_circle(cv, right - sw - 9.0, y + FOOTER / 2.0, 3.5, if self.dirty { th.color("palette.accent") } else { fade(muted, 0.5) });
        text.draw_right(cv, &status, right, base, SIZE, Weight::Regular, muted);
        let mid = right - sw - 24.0;
        let left = if self.readout.is_empty() { self.hint() } else { &self.readout };
        let c = if self.readout.is_empty() { muted } else { th.color("palette.text") };
        let x = self.words_x();
        text.draw_fit(cv, left, x, base, SIZE, Weight::Regular, c, (mid - x).max(20.0));
    }

    fn paint_pane(&self, cv: &mut Canvas, p: Pane) {
        for v in VIEWS {
            let view = self.view(v);
            // The piano is under every pane.
            if v == V::Piano || Studio::pane_of(v) != p || !view.is_shown() {
                continue;
            }
            let a = view.area;
            if v == V::Browser {
                view.sy.pane(cv, view.zone_rect(Zone::Main));
            }
            if cv.visible(a.0, a.1, a.2, a.3) {
                self.paint_view(cv, v);
            }
        }
    }

    /// A view as it stands.
    pub fn paint_view(&self, cv: &mut Canvas, v: V) {
        let th = theme::current();
        let line = th.color("control.separator");
        let view = self.view(v);
        let a = view.area;
        if cv.visible(a.0, a.1, a.2, a.3) {
            match v {
                _ if self.on_board => {}
                V::Strip => parts::side_ground(cv, a),
                // The names of the tracks stand on the side's ground.
                V::Arr | V::Lch if a.0 == 0.0 && a.1 <= BAR => parts::side_ground(cv, (a.0, a.1, self.head_w(), a.3)),
                V::Lch if a.0 > 0.0 => fill_rect(cv, a.0 - 1.0, a.1, 1.0, a.3, line),
                V::Lch if a.1 > BAR => fill_rect(cv, a.0, a.1 - 1.0, a.2, 1.0, line),
                V::Insert => {
                    fill_rect(cv, a.0, a.1, a.2, a.3, fade(th.color("palette.text"), 0.03));
                    if a.0 > 0.0 {
                        fill_rect(cv, a.0 - 1.0, a.1, 1.0, a.3, line);
                    }
                }
                _ => {}
            }
            view.paint(cv, |cv, i| {
                let mut text = self.text.borrow_mut();
                self.paint_item(cv, &mut text, i);
            });
            if let Some(m) = self.marquee_rect(v) {
                let (ox, oy) = view.origin(Zone::Main);
                lite_ui::canvas::clipped(cv, view.zone_rect(Zone::Main), |cv| cv.shifted(ox, oy, |cv| m.paint(cv)));
            }
            if v == V::Arr {
                self.paint_playhead(cv);
            }
        }
    }

    /// The playhead over the lanes: a line one pixel wide.
    fn paint_playhead(&self, cv: &mut Canvas) {
        if let Some(r) = self.recorded_rect() {
            fill_rrect(cv, r.0, r.1, r.2, r.3, 6.0, fade(theme::current().color("palette.danger"), 0.35));
        }
        if let Some((x, r)) = self.shown.head.and_then(|x| Some((x, self.head_strip(x)?))) {
            let _ = x;
            timeline::playhead(cv, r.0 + 1.0, r.1, r.3);
        }
    }

    /// The strip of the window a playhead at content place `x` covers.
    pub fn head_strip(&self, x: f32) -> Option<R> {
        let v = self.view(V::Arr);
        let (m, t) = (v.zone_rect(Zone::Main), v.zone_rect(Zone::Top));
        let sx = v.origin(Zone::Main).0 + x;
        (sx >= m.0 && sx < m.0 + m.2).then(|| timeline::playhead_rect(sx, t.1, t.3 + m.3))
    }

    pub fn paint_over(&self, cv: &mut Canvas) {
        if let Some(Drag::Source(s, (x, y))) = self.drag {
            let c = dot_color(Studio::source(s).1);
            fill_circle(cv, x, y, 9.0, fade(c, 0.3));
            fill_circle(cv, x, y, 5.0, c);
        }
        let mut text = self.text.borrow_mut();
        let pages = self.pages();
        self.top.paint_menu(cv, &mut text, &self.fill(&pages), |i| self.fx.get(Hit::MoreRow(i as u8)));
        if let Some((_, m)) = &self.select {
            m.paint(cv, &mut text, |i| self.fx.get(Hit::Row(i as u16 | 0x8000)));
        }
        if let Some(m) = &self.menu {
            m.paint(cv, &mut text);
        }
        let win = (0.0, 0.0, self.w, self.h);
        if let Some(p) = &self.prompt {
            p.paint(cv, &mut text, win, [self.fx.get(Hit::No), self.fx.get(Hit::Yes)]);
        }
        if let Some((d, _)) = &self.ask {
            d.paint(cv, &mut text, win, [self.fx.get(Hit::No), self.fx.get(Hit::Yes)]);
            if let Some(r) = self.save_first_rect(&text) {
                Button::new(crate::views::t("plugin.studio.common.save"), ButtonKind::Primary).paint(cv, &mut text, r, self.fx.get(Hit::SaveFirst));
            }
        }
        if self.toast.shown() {
            self.toast.paint(cv, &mut text);
        }
    }

    /* ── items ── */

    fn paint_item(&self, cv: &mut Canvas, text: &mut Text, it: &Item) {
        let th = theme::current();
        let r = it.r;
        let hover = it.hit.map_or(0.0, |h| self.fx.get(h));
        let (fg, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
        match &it.kind {
            Kind::Text { s, size, weight, tone: tn, at } => {
                let c = tone(*tn);
                let base = |lines: usize, i: usize| (r.1 + r.3 / 2.0 + size * 0.36 - (lines as f32 - 1.0) * size * 0.68 + i as f32 * size * 1.36).round();
                match at {
                    At::Left => {
                        text.draw_fit(cv, s, r.0, base(1, 0), *size, *weight, c, r.2);
                    }
                    At::Right => {
                        text.draw_right(cv, s, r.0 + r.2, base(1, 0), *size, *weight, c);
                    }
                    At::Center => {
                        let mut lines = Vec::new();
                        text.wrap(s, *size, *weight, r.2, &mut lines);
                        for (i, (a, b)) in lines.iter().enumerate() {
                            text.draw_center(cv, &s[*a..*b], r.0 + r.2 / 2.0, base(lines.len(), i), *size, *weight, c);
                        }
                    }
                }
            }
            Kind::Eyebrow(s) => lite_ui::editorial::eyebrow(cv, text, r.0, r.1 + 12.0, s, None),
            Kind::Button { label, icon: ic, kind, on } => {
                // The icon is drawn here: a button takes a function, not a name.
                let w = if ic.is_some() { 18.0 } else { 0.0 };
                Button::new("", *kind).paint(cv, text, r, hover);
                if *on {
                    fill_rrect(cv, r.0, r.1, r.2, r.3, 6.0, fade(accent, 0.15));
                }
                let size = 13.0;
                let lw = text.width(label, size, Weight::Medium).min(r.2 - w - 12.0);
                let x = (r.0 + (r.2 - lw - w) / 2.0).round();
                let cy = r.1 + r.3 / 2.0;
                if let Some(n) = ic {
                    icon::draw(cv, n, x + 6.0, cy, 14.0, muted);
                }
                text.draw_fit(cv, label, x + w, (cy + size * 0.36).round(), size, Weight::Medium, fg, r.2 - w - 8.0);
            }
            Kind::Icon { name, on, size } => {
                IconButton::new(name).size(*size).color(mix(muted, fg, hover)).selected(*on).paint(cv, r, hover);
            }
            Kind::Letter { s, on, warn } => {
                let c = if *s == "R" { th.color("palette.danger") } else if *warn { th.color("control.warn") } else { accent };
                fill_rrect(cv, r.0, r.1, r.2, r.3, 5.0, if *on { c } else { fade(fg, 0.07 + 0.07 * hover) });
                text.draw_center(cv, s, r.0 + r.2 / 2.0, r.1 + 14.0, 11.0, Weight::Medium, if *on { th.color("palette.on_accent") } else { muted });
            }
            Kind::Select(label) => {
                let open = matches!((&self.select, it.hit), (Some((s, _)), Some(Hit::Select(h))) if *s == h);
                Select::new(label).small().open(open).paint(cv, text, r, hover);
            }
            Kind::Knob { p, small } => {
                // A ring in the track's colour says a line moves this knob;
                // while a line waits, the knobs that can take it light up.
                if let Some((t, path)) = self.lane_path(*p) {
                    if let Some(tr) = self.arr.tracks.get(t) {
                        if tr.automation.lanes.iter().any(|l| l.param == path) {
                            let c = track_color(tr.color);
                            fill_rrect(cv, r.0, r.1 - 2.0, r.2, r.3 + 2.0, 10.0, fade(c, 0.2));
                            fill_circle(cv, r.0 + r.2 - 7.0, r.1 + 5.0, 3.5, c);
                        } else if !self.is_maker() && tr.mods.iter().any(|m| m.to.iter().any(|x| x.param == path)) {
                            // One it moves in violet, one its modulator takes back
                            // when pressed more so.
                            let c = dot_color(device("LFO"));
                            let mine = self.connect == Some(t) && self.link.and_then(|m| tr.mods.get(m as usize)).is_some_and(|m| m.to.iter().any(|x| x.param == path));
                            fill_rrect(cv, r.0, r.1 - 2.0, r.2, r.3 + 2.0, 10.0, fade(c, if mine { 0.34 } else { 0.18 }));
                            fill_circle(cv, r.0 + r.2 - 7.0, r.1 + 5.0, 3.5, c);
                        } else if self.connect == Some(t) && self.link.is_none_or(|m| tr.mods.get(m as usize).is_some_and(|m| m.may(&path))) {
                            fill_rrect(cv, r.0, r.1 - 2.0, r.2, r.3 + 2.0, 10.0, fade(accent, 0.14 + 0.1 * hover));
                        }
                    }
                }
                let spec = self.spec(*p);
                let v = self.playing_value(*p).unwrap_or_else(|| self.value(*p));
                let mut d = dial_of(&spec, v);
                // On the page of an instrument a ring is filled up to its value,
                // like the faders; elsewhere it tells what was changed.
                let filled = self.is_maker();
                if filled {
                    let now = d.value();
                    d = Dial::new(now, now + 1.0, 0.0, now);
                }
                if matches!(&self.drag, Some(Drag::Knob { hit, .. }) if *hit == Hit::Knob(*p)) {
                    d.press(0.0);
                }
                let c = self.knob_color(*p).map(dot_color);
                let label = match p {
                    P::Macro(m) => self.macro_label(*m),
                    p => self.short_label(*p),
                };
                if matches!(self.drag, Some(Drag::Source(..))) && (*p == P::VLevel || *p == P::VPan || self.lane_path(*p).is_some()) {
                    fill_rrect(cv, r.0, r.1 - 2.0, r.2, r.3 + 2.0, 10.0, fade(accent, 0.14 + 0.12 * hover));
                }
                dial::paint_colored(cv, text, r, if *small { SMALL } else { dial::KNOB }, &d, label.as_ref().unwrap_or(&spec.label), &self.written(*p, v), hover, c);
                let size = if *small { SMALL } else { dial::KNOB };
                let place = if spec.log { (v.max(1e-9) / spec.min.max(1e-9)).ln() / (spec.max / spec.min.max(1e-9)).ln() } else { (v - spec.min) / (spec.max - spec.min).max(1e-9) } as f32;
                if filled {
                    let zero = if spec.min < 0.0 && !spec.log { (-spec.min / (spec.max - spec.min).max(1e-9)) as f32 } else { 0.0 };
                    let turn = |t: f32| (0.75 + 1.5 * t.clamp(0.0, 1.0)) * std::f32::consts::PI;
                    let (cx, cy, rad) = (r.0 + r.2 / 2.0, r.1 + size / 2.0, 18.0 * size / 44.0);
                    if (place - zero).abs() > 0.004 {
                        let pts: Vec<(f32, f32)> = (0..=40).map(|n| turn(zero + (place - zero) * n as f32 / 40.0)).map(|a| (cx + rad * a.cos(), cy + rad * a.sin())).collect();
                        ribbon(cv, &pts, 2.6 * size / 44.0 + 0.4, c.unwrap_or(accent));
                    }
                }
                // How far what moves it takes it, around it.
                for (i, (c, by)) in self.movers(*p).into_iter().take(2).enumerate() {
                    let c = dot_color(c);
                    let (cx, cy, far) = (r.0 + r.2 / 2.0, r.1 + size / 2.0, size / 2.0 + 0.5 + i as f32 * 2.5);
                    let turn = |t: f32| (0.75 + 1.5 * t.clamp(0.0, 1.0)) * std::f32::consts::PI;
                    let pts: Vec<(f32, f32)> = (0..=16).map(|n| turn(place + by * n as f32 / 16.0)).map(|a| (cx + far * a.cos(), cy + far * a.sin())).collect();
                    ribbon(cv, &pts, 2.0, c);
                    fill_circle(cv, r.0 + r.2 - 4.0 - i as f32 * 8.0, r.1 + 3.0, 2.8, c);
                }
            }
            Kind::Fader { p, meter } => fader::paint(cv, text, r, self.value(*p) as f32, Some(self.meter(*meter)), hover),
            Kind::Meter(m) => fader::paint_meter(cv, r, self.meter(*m), false),
            Kind::Note { s, tone: tn } => {
                let mut lines = Vec::new();
                text.wrap(s, 12.5, Weight::Regular, r.2, &mut lines);
                for (i, (a, b)) in lines.iter().enumerate() {
                    text.draw(cv, &s[*a..*b], r.0, r.1 + 12.5 + i as f32 * lite_ui::theme::line(17.0), 12.5, Weight::Regular, tone(*tn));
                }
            }
            Kind::Area(a) => {
                let (area, hint) = match a {
                    Area::Style => (&self.songs.style, "plugin.studio.ai.stylePlaceholder"),
                    Area::Lyrics => (&self.songs.lyrics, ""),
                };
                area.paint(cv, text, if hint.is_empty() { "" } else { lite_ui::i18n::t(hint) });
            }
            Kind::Song(i) => {
                let (s, at) = self.song_line(*i);
                text.draw_fit(cv, &s, r.0, r.1 + 11.0, 12.5, Weight::Regular, muted, r.2);
                if let Some(f) = at {
                    lite_ui::feedback::progress(cv, (r.0, r.1 + 19.0, r.2, 4.0), f, false);
                }
            }
            Kind::Field { f, value, hint, size } => self.paint_field(cv, text, r, *f, value, hint, *size, hover),
            Kind::Card { dot, faded } => {
                fill_rrect(cv, r.0, r.1, r.2, r.3, 10.0, fade(fg, if *faded { 0.025 } else { 0.05 }));
                if let Some(d) = dot {
                    fill_circle(cv, r.0 + 12.0, r.1 + 13.0, 4.0, fade(dot_color(*d), if *faded { 0.35 } else { 1.0 }));
                }
            }
            Kind::Chip { label, on, dot } => {
                fill_rrect(cv, r.0, r.1, r.2, r.3, r.3 / 2.0, if *on { fade(accent, 0.18) } else { fade(fg, 0.04 + 0.05 * hover) });
                let mut x = r.0 + 9.0;
                if let Some(d) = dot {
                    fill_circle(cv, x + 3.0, r.1 + r.3 / 2.0, 3.5, track_color(*d));
                    x += 13.0;
                }
                let size = if r.3 < 22.0 { 10.5 } else { 12.5 };
                text.draw_fit(cv, label, x, (r.1 + r.3 / 2.0 + size * 0.36).round(), size, Weight::Medium, if *on { accent } else { fg }, r.0 + r.2 - x - 6.0);
            }
            Kind::Dot(c) => fill_circle(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, r.2 / 2.0, dot_color(*c)),
            Kind::Pad { label, on } => {
                fill_rrect(cv, r.0, r.1, r.2, r.3, 7.0, if *on { accent } else { fade(fg, 0.07 + 0.07 * hover) });
                let c = if *on { th.color("palette.on_accent") } else { fg };
                let w = text.width(label, 11.5, Weight::Medium).min(r.2 - 4.0);
                text.draw_fit(cv, label, (r.0 + (r.2 - w) / 2.0).round(), (r.1 + r.3 / 2.0 + 4.0).round(), 11.5, Weight::Medium, c, r.2 - 4.0);
            }
            Kind::Piano => self.paint_piano(cv, text, r),
            Kind::Xy => {
                fill_rrect(cv, r.0, r.1, r.2, r.3, 8.0, fade(fg, 0.05));
                fill_rect(cv, r.0 + r.2 / 2.0, r.1 + 4.0, 1.0, r.3 - 8.0, fade(fg, 0.12));
                let t = self.dj.tracks.get(self.dj_track as usize).copied().unwrap_or_default();
                let (x, y) = (r.0 + (t.filter + 1.0) / 2.0 * r.2, r.1 + (1.0 - t.echo) * r.3);
                fill_circle(cv, x.clamp(r.0 + 7.0, r.0 + r.2 - 7.0), y.clamp(r.1 + 7.0, r.1 + r.3 - 7.0), 7.0, accent);
            }
            Kind::Bars(t, m) => {
                fill_rrect(cv, r.0, r.1, r.2, r.3, 8.0, fade(fg, 0.05));
                let Some(m) = self.modulator(*t, *m) else { return };
                let c = dot_color(device("LFO"));
                let w = r.2 / m.steps.len().max(1) as f32;
                for (i, v) in m.steps.iter().enumerate() {
                    let h = (r.3 * v.clamp(0.0, 1.0) as f32).max(2.0);
                    fill_rrect(cv, r.0 + i as f32 * w + 1.0, r.1 + r.3 - h, w - 2.0, h, 2.0, fade(c, if m.bypass { 0.3 } else { 0.6 + 0.25 * hover }));
                }
            }
            Kind::NoteRow(on) => self.paint_note_row(cv, r, *on, fg, dot_color(device("MIDI"))),
            Kind::Sound => {
                fill_rrect(cv, r.0, r.1, r.2, r.3, 8.0, fade(fg, 0.05 + 0.03 * hover));
                let Some(info) = self.sound_info() else {
                    text.draw_fit(cv, lite_ui::i18n::t("lite.studio.sample.choose"), r.0 + 14.0, r.1 + r.3 / 2.0 + 4.5, 13.0, Weight::Medium, muted, r.2 - 28.0);
                    return;
                };
                let c = dot_color(device("Sampler"));
                paint_wave(cv, r, &info.peaks, 0.0, 1.0, 1.0, fade(c, 0.8));
                let Some(v) = self.voice() else { return };
                let (from, to) = (edit::knob_value(v, "start") as f32, edit::knob_value(v, "end") as f32);
                bar(cv, r.0, r.1, r.2 * from, r.3, fade(th.color("palette.panel"), 0.6));
                bar(cv, r.0 + r.2 * to, r.1, r.2 * (1.0 - to), r.3, fade(th.color("palette.panel"), 0.6));
                for at in self.sound_cuts().unwrap_or_default() {
                    bar(cv, r.0 + r.2 * (at / info.duration.max(0.01)) as f32 - 0.5, r.1, 1.0, r.3, fade(fg, 0.7));
                }
            }
            Kind::Curve(s) => self.paint_curve(cv, text, *s, r, hover),
            // A place to press, drawn by what is under it.
            Kind::Line => self.paint_grip(cv, it, hover),
            Kind::Row { label, sub, icon: ic, dot, on } => {
                data::row_ground(cv, r, *on, hover);
                let cy = r.1 + r.3 / 2.0;
                if let Some(n) = ic {
                    icon::draw(cv, n, r.0 + 18.0, cy, 16.0, muted);
                }
                if let Some(d) = dot {
                    fill_circle(cv, r.0 + 18.0, cy, 5.0, track_color(*d));
                }
                let max = r.2 - 44.0 - self.row_tools(it.hit) as f32 * 28.0;
                if sub.is_empty() {
                    text.draw_fit(cv, label, r.0 + 34.0, cy + 4.5, 13.0, Weight::Medium, fg, max);
                } else {
                    text.draw_fit(cv, label, r.0 + 34.0, cy - 2.0, 13.0, Weight::Medium, fg, max);
                    text.draw_fit(cv, sub, r.0 + 34.0, cy + 13.0, 11.0, Weight::Regular, muted, max);
                }
            }
            Kind::Head { track, on } => {
                if let Some(t) = self.arr.tracks.get(*track as usize) {
                    self.paint_head(cv, r, t.color, *on, hover);
                }
            }
            Kind::LaunchHead { track } => {
                if let Some(t) = self.lch.tracks.get(*track as usize) {
                    self.paint_head(cv, r, t.color, false, hover);
                }
            }
            Kind::Ruler => timeline::ruler(cv, text, r, &self.scale, &timeline::Marks { length: self.arr.length_beats, looped: self.looped, start: self.start_beat }),
            Kind::LaneBack { track } => {
                timeline::grid(cv, r, &self.scale);
                let end = self.scale.x(self.arr.length_beats);
                bar(cv, r.0 + end, r.1, (r.2 - end).max(0.0), r.3, fade(fg, 0.035));
                if self.arr.tracks.get(*track as usize).is_some_and(|t| !lite_studio_core::live::is_open(&self.arr, t)) {
                    fill_rect(cv, r.0, r.1, r.2, r.3, fade(fg, 0.05));
                }
                fill_rect(cv, r.0, r.1 + r.3 - 1.0, r.2, 1.0, th.color("control.separator"));
            }
            Kind::Clip(i) => self.paint_clip(cv, text, *i as usize, r, hover),
            Kind::Ghost(i) => self.paint_ghost(cv, text, *i as usize, r),
            Kind::Auto { track, lane } => self.paint_lane(cv, *track as usize, *lane as usize, r),
            Kind::Cell(t, s) => self.paint_cell(cv, text, *t as usize, *s as usize, r, hover),
            Kind::StepNumbers => {
                let steps = self.pattern().map_or(16, |p| p.steps as usize);
                lite_ui::stepgrid::StepGrid { steps, rows: 1, cell: (self.step_w(), 0.0) }.numbers(cv, text, r.1, self.shown.step);
            }
            Kind::Steps => self.paint_steps(cv, text),
            Kind::Keys => {
                let Some(p) = self.pattern() else { return };
                self.roll().keys(cv, text, self.key_down, |d| edit::is_black(d, &p.tuning), |d| edit::degree_label(d, &p.tuning));
            }
            Kind::Roll => {
                let Some(p) = self.pattern() else { return };
                let hot = match self.drag {
                    Some(Drag::Notes { i, .. }) => Some(i),
                    Some(Drag::Marquee(_)) => None,
                    _ => self.hover_cell.map(|c| c.0),
                };
                let notes = self.roll_notes();
                self.paint_roll(cv, text, p, &notes, hot);
                // The notes Del removes, framed.
                for n in self.framed_notes().into_iter().filter_map(|i| notes.get(i)) {
                    let (x, y, w, h) = self.roll().rect(n);
                    for (x, y, w, h) in [(x - 1.0, y - 1.0, w + 2.0, 2.0), (x - 1.0, y + h - 1.0, w + 2.0, 2.0), (x - 1.0, y + 1.0, 2.0, h - 2.0), (x + w - 1.0, y + 1.0, 2.0, h - 2.0)] {
                        fill_rect(cv, x, y, w, h, fg);
                    }
                }
            }
            Kind::Cables => self.paint_cables(cv, r),
            Kind::Graph(g) => self.paint_graph(cv, text, *g, r, hover),
            Kind::Slide { p, up } => self.paint_slide(cv, r, *p, *up, hover),
            Kind::Scope => self.paint_scope(cv, r),
            Kind::Map => self.paint_map(cv, r),
            Kind::Hollow => {
                let (x, y) = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
                fill_circle(cv, x, y, r.2 / 2.0 - 3.0, fade(fg, 0.05 + 0.05 * hover));
                icon::draw(cv, "ui/plus", x, y, 14.0, mix(muted, fg, hover));
            }
            Kind::Module(i) => self.paint_module(cv, text, *i as usize, r, hover),
            Kind::Waveform => {
                if let Some(c) = self.audio_clip() {
                    fill_rrect(cv, r.0, r.1, r.2, r.3, 8.0, fade(fg, 0.05));
                    if let Some(i) = c.audio.as_ref().and_then(|a| self.infos.get(&a.src)).and_then(|i| i.as_ref().ok()) {
                        let g = lite_studio_core::dsp::util::db_to_gain(c.gain_db);
                        paint_wave(cv, (r.0 + 6.0, r.1 + 4.0, r.2 - 12.0, r.3 - 8.0), &i.peaks, 0.0, 1.0, g, fade(accent, 0.8));
                        // The part the clip plays.
                        let a = c.audio.as_ref().map_or(0.0, |a| a.offset / i.duration.max(0.01)) as f32;
                        let b = a + (self.clip_beats(c) * 60.0 / c.audio.as_ref().map_or(self.arr.bpm, |a| a.tempo(self.arr.bpm)) / i.duration.max(0.01)) as f32;
                        let (w, x) = (r.2 - 12.0, r.0 + 6.0);
                        bar(cv, x, r.1, w * a.clamp(0.0, 1.0), r.3, fade(th.color("palette.panel"), 0.6));
                        bar(cv, x + w * b.clamp(0.0, 1.0), r.1, w * (1.0 - b.clamp(0.0, 1.0)), r.3, fade(th.color("palette.panel"), 0.6));
                    }
                }
            }
            Kind::Play => IconButton::new(if self.is_sounding() { "ui/stop" } else { "ui/play" }).key().paint(cv, r, hover),
            Kind::LoadBar => {}
        }
    }

    /// Buttons at the right of a browser row, to keep its text off them.
    fn row_tools(&self, h: Option<Hit>) -> usize {
        let Some(Hit::Row(n)) = h else { return 0 };
        self.view(V::Browser).items.iter().filter(|i| matches!(i.hit, Some(Hit::RowAction(m, _)) if m == n)).count()
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_field(&self, cv: &mut Canvas, text: &mut Text, r: R, f: F, value: &str, hint: &str, size: f32, hover: f32) {
        let th = theme::current();
        if let Some((_, field)) = self.editing.as_ref().filter(|(e, _)| *e == f) {
            field.paint(cv, text, r, size, hint);
            return;
        }
        if f == F::Search {
            self.search.paint(cv, text, r, size, hint);
            return;
        }
        // At rest a field is its text; the frame comes with the pointer.
        let framed = matches!(f, F::Bpm | F::Clip | F::Pad | F::SongTitle);
        if framed {
            fill_rrect(cv, r.0, r.1, r.2, r.3, 7.0, fade(th.color("palette.text"), 0.05 + 0.04 * hover));
        } else {
            widgets::highlight(cv, r, 7.0, 0.06, hover);
        }
        let (s, c) = if value.is_empty() { (hint, th.color("palette.muted")) } else { (value, th.color("palette.text")) };
        let x = r.0 + if framed || f == F::Title { 9.0 } else { 4.0 };
        text.draw_fit(cv, s, x, (r.1 + r.3 / 2.0 + size * 0.36).round(), size, Weight::Medium, c, r.0 + r.2 - x - 4.0);
    }

    fn paint_head(&self, cv: &mut Canvas, r: R, color: u32, on: bool, hover: f32) {
        let th = theme::current();
        let fg = th.color("palette.text");
        fill_rect(cv, r.0, r.1, r.2, r.3, fade(fg, if on { 0.08 } else { 0.02 + 0.02 * hover }));
        fill_rect(cv, r.0, r.1 + 4.0, 3.0, r.3 - 8.0, track_color(color));
        fill_rect(cv, r.0, r.1 + r.3 - 1.0, r.2, 1.0, th.color("control.separator"));
    }

    fn paint_grip(&self, cv: &mut Canvas, it: &Item, hover: f32) {
        let r = it.r;
        let th = theme::current();
        match it.hit {
            Some(Hit::ClipStart(_) | Hit::ClipEnd(_)) if hover > 0.0 => {
                fill_rrect(cv, r.0 + 2.0, r.1 + 12.0, 3.0, r.3 - 24.0, 1.5, fade(th.color("palette.text"), 0.7 * hover));
            }
            Some(Hit::CellPlay(t, s)) => {
                let st = self.shown.launch.get(t as usize).copied().unwrap_or_default();
                let playing = st.playing == Some(s);
                let b = IconButton::new(if playing { "ui/stop" } else { "ui/play" }).size(11.0).fill(fade(th.color("palette.text"), 0.08));
                b.active(playing || st.queued == Some(s)).paint(cv, (r.0 + r.2 / 2.0 - 11.0, r.1 + r.3 / 2.0 - 11.0, 22.0, 22.0), hover);
            }
            Some(Hit::Port(m, p, input)) => {
                let Some(module) = self.patch().and_then(|p| p.modules.get(m as usize)) else { return };
                let (ins, outs) = Studio::ports(&module.kind);
                let ctrl = if input { &ins } else { &outs }.get(p as usize).is_some_and(|p| p.1);
                let (x, y) = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
                // With a cable in hand, those that take it are larger.
                let more = match self.drag {
                    Some(Drag::Cable { module, input: from, .. }) if module != m as usize && from != input => 1.5 + hover,
                    _ => hover,
                };
                fill_circle(cv, x, y, 5.0 + more, th.color("palette.panel"));
                fill_circle(cv, x, y, 4.0 + more, cable_color(ctrl));
                fill_circle(cv, x, y, 1.6, th.color("palette.panel"));
            }
            _ => {}
        }
    }

    /* ── clips ── */

    /// A clip's sketch, made again only when its pattern changed.
    fn sketch(&self, c: &ArrangementClip) -> Rc<Sketch> {
        let mut cache = self.sketches.borrow_mut();
        match cache.get(&c.uid) {
            Some((v, s)) if *v == self.version => s.clone(),
            _ => {
                let s = Rc::new(edit::sketch(&c.pattern));
                cache.insert(c.uid, (self.version, s.clone()));
                s
            }
        }
    }

    fn paint_clip(&self, cv: &mut Canvas, text: &mut Text, i: usize, r: R, hover: f32) {
        let Some(c) = self.arr.clips.get(i) else { return };
        let Some(t) = edit::track_of(&self.arr, c) else { return };
        let th = theme::current();
        let (fg, tr) = (th.color("palette.text"), &self.arr.tracks[t]);
        let open = lite_studio_core::live::is_open(&self.arr, tr);
        let color = track_color(tr.color);
        let name = match &c.audio {
            Some(a) if !a.name.is_empty() => &a.name,
            Some(a) => &a.src,
            None => &c.pattern.title,
        };
        let sel = self.framed_clips().contains(&c.uid);
        if self.on_board {
            // Filled with its color, what it holds dark on it.
            let look = timeline::ClipLook { label: if r.2 > 24.0 { name } else { "" }, color, selected: sel, ghost: false, dim: !open, hover, left: self.view(V::Arr).sx.offset() };
            timeline::solid_clip(cv, text, r, &look, |cv, inner| self.clip_body(cv, c, r, inner, fade(lite_ui::loom::hex(DARK), if open { 0.8 } else { 0.5 })));
        } else {
            if sel {
                fill_rrect(cv, r.0 - 1.0, r.1 - 1.0, r.2 + 2.0, r.3 + 2.0, 7.0, fg);
            }
            fill_rrect(cv, r.0, r.1, r.2, r.3, 6.0, mix(th.color("palette.panel"), color, if open { 0.30 + 0.08 * hover } else { 0.10 }));
            self.clip_body(cv, c, r, (r.0 + 1.0, r.1 + 15.0, r.2 - 2.0, r.3 - 18.0), fade(mix(color, fg, 0.55), if open { 0.9 } else { 0.4 }));
        }
        let (fg, ppb) = (if self.on_board { lite_ui::loom::hex(DARK) } else { fg }, self.scale.ppb);
        let own = c.audio.is_none() && c.pattern.own_sound && r.2 > 30.0;
        if own {
            icon::draw(cv, crate::views::OWN, r.0 + r.2 - 10.0, r.1 + 8.0, 11.0, fg);
        }
        if self.on_board {
            if c.gain_db.abs() > 0.05 && r.2 > 110.0 {
                text.draw_right(cv, &format!("{:+.1} dB", c.gain_db), r.0 + r.2 - if own { 20.0 } else { 6.0 }, r.1 + 11.5, 9.5, Weight::Regular, fg);
            }
        } else if r.2 > 24.0 {
            // The name stays in sight while a long clip scrolls under.
            let left = self.view(V::Arr).sx.offset() + 6.0;
            let x = if left + 60.0 < r.0 + r.2 { left.max(r.0 + 6.0) } else { r.0 + 6.0 };
            let end = text.draw_fit(cv, name, x, r.1 + 11.0, 10.5, Weight::Medium, fade(fg, if open { 1.0 } else { 0.5 }), r.0 + r.2 - x - if own { 20.0 } else { 6.0 });
            if c.gain_db.abs() > 0.05 && end + 50.0 < r.0 + r.2 {
                text.draw(cv, &format!("{:+.1} dB", c.gain_db), end + 6.0, r.1 + 11.0, 9.5, Weight::Regular, th.color("palette.muted"));
            }
        }
        // Where the scissors would cut, with the bar and the beat.
        if let Some((_, beat)) = self.cut_at.filter(|(at, _)| *at == i) {
            let x = (r.0 + (beat - c.start) as f32 * ppb).round();
            if x > r.0 && x < r.0 + r.2 {
                fill_rect(cv, x, r.1, 1.0, r.3, fg);
                let label = format!("{}.{}", (beat / 4.0).floor() as u64 + 1, number(beat % 4.0 + 1.0));
                fill_rrect(cv, x + 3.0, r.1 + r.3 - 16.0, 34.0, 14.0, 3.0, fg);
                text.draw_fit(cv, &label, x + 6.0, r.1 + r.3 - 5.5, 9.5, Weight::Medium, th.color("palette.panel"), 30.0);
            }
        }
    }

    /// What a clip holds, its notes or its waveform in `ink`, in `inner` of its card `r`.
    /// A clip of the ending that is proposed, as it would be.
    fn paint_ghost(&self, cv: &mut Canvas, text: &mut Text, i: usize, r: R) {
        let Some((c, t)) = self.ending.as_ref().and_then(|e| e.arr.clips.get(i)).and_then(|c| Some((c, edit::track_of(&self.arr, c)?))) else { return };
        let look = timeline::ClipLook { label: "", color: track_color(self.arr.tracks[t].color), selected: false, ghost: false, dim: false, hover: 0.0, left: self.view(V::Arr).sx.offset() };
        timeline::solid_clip(cv, text, r, &look, |cv, inner| self.clip_body(cv, c, r, inner, fade(lite_ui::loom::hex(DARK), 0.8)));
    }

    fn clip_body(&self, cv: &mut Canvas, c: &ArrangementClip, r: R, inner: R, ink: Color) {
        let beats = self.clip_beats(c) as f32;
        let (fg, ppb) = (theme::current().color("palette.text"), self.scale.ppb);
        let clip = cv.clip();
        if let Some(a) = &c.audio {
            if let Some(info) = self.infos.get(&a.src).and_then(|i| i.as_ref().ok()) {
                let d = info.duration.max(0.01);
                let from = (a.offset / d) as f32;
                let to = from + (beats as f64 * 60.0 / a.tempo(self.arr.bpm) / d) as f32;
                paint_wave(cv, inner, &info.peaks, from, to, lite_studio_core::dsp::util::db_to_gain(c.gain_db), ink);
                let px = |s: f64| (s * self.arr.bpm / 60.0) as f32 * ppb;
                for (w, left) in [(px(a.fade_in), true), (px(a.fade_out), false)] {
                    if w > 3.0 {
                        fade_line(cv, r, w.min(r.2), left, fade(fg, 0.6));
                    }
                }
            }
        } else {
            let s = self.sketch(c);
            let off = c.offset_beats as f32;
            // Only the passes the damaged area shows.
            let x0 = ((clip.0 - r.0) / ppb).max(0.0);
            let x1 = ((clip.0 + clip.2 - r.0) / ppb).min(beats);
            let (p0, p1) = if c.looped { (((x0 + off) / s.beats).floor() as i32, ((x1 + off) / s.beats).ceil() as i32) } else { (0, 1) };
            let mel_h = if s.drums.is_empty() { inner.3 } else if s.notes.is_empty() { 0.0 } else { inner.3 * 0.6 };
            let lo = s.notes.iter().map(|n| n.2).min().unwrap_or(0);
            let hi = s.notes.iter().map(|n| n.2).max().unwrap_or(0);
            let span = (hi - lo + 1).max(1) as f32;
            let nh = (mel_h / span - 0.5).clamp(1.5, 5.0);
            let dh = (inner.3 - mel_h) / s.drums.len().max(1) as f32;
            let dw = (ppb / 8.0 - 1.0).clamp(1.5, 4.0);
            for p in p0..p1.max(p0) {
                let base = p as f32 * s.beats - off;
                if c.looped && p > 0 && base > 0.05 && base < beats {
                    bar(cv, r.0 + base * ppb, r.1 + 2.0, 1.0, 8.0, fade(fg, 0.35));
                }
                for n in &s.notes {
                    let (a, b) = ((base + n.0).max(0.0), (base + n.0 + n.1).min(beats));
                    if b > a {
                        let y = inner.1 + (hi - n.2) as f32 / span * (mel_h - nh).max(0.0);
                        bar(cv, r.0 + a * ppb, y, ((b - a) * ppb - 1.0).max(1.5), nh, ink);
                    }
                }
                for (k, hits) in s.drums.iter().enumerate() {
                    let y = inner.1 + mel_h + k as f32 * dh;
                    for h in hits {
                        let at = base + h.0;
                        if (0.0..beats).contains(&at) {
                            bar(cv, r.0 + at * ppb, y + dh * 0.15, dw, (dh * 0.7).max(1.0), ink);
                        }
                    }
                }
            }
        }
    }

    fn paint_lane(&self, cv: &mut Canvas, t: usize, l: usize, r: R) {
        let th = theme::current();
        let fg = th.color("palette.text");
        fill_rect(cv, r.0, r.1, r.2, r.3, fade(fg, 0.025));
        timeline::grid(cv, r, &self.scale);
        fill_rect(cv, r.0, r.1 + r.3 - 1.0, r.2, 1.0, th.color("control.separator"));
        let Some(tr) = self.arr.tracks.get(t) else { return };
        let path = tr.automation.lanes.get(l).map_or("track.level", |l| l.param.as_str());
        let (min, max) = self.lane_range(t, path);
        let y = |v: f64| r.1 + 5.0 + (r.3 - 10.0) * (1.0 - ((v - min) / (max - min).max(1e-9)).clamp(0.0, 1.0)) as f32;
        let base = y(edit::base_value(&self.arr, t, path));
        let color = track_color(tr.color);
        let Some(lane) = tr.automation.lanes.get(l).filter(|l| !l.points.is_empty()) else {
            // Where the knob stands, waiting for points: dashed, in view only.
            let clip = cv.clip();
            let mut x = r.0 + ((clip.0 - r.0) / 10.0).floor().max(0.0) * 10.0;
            while x < (clip.0 + clip.2).min(r.0 + r.2) {
                fill_rect(cv, x, base.round() - 1.0, 6.0, 2.0, fade(color, 0.7));
                x += 10.0;
            }
            return;
        };
        fill_rect(cv, r.0, base, r.2, 1.0, fade(fg, 0.2));
        let pts: Vec<(f32, f32)> = lane.points.iter().map(|p| (r.0 + self.scale.x(p.beat), y(p.value))).collect();
        let mut line = vec![(r.0, pts[0].1)];
        line.extend(&pts);
        line.push((r.0 + r.2, pts[pts.len() - 1].1));
        polyline(cv, &line, 1.5, color);
        for (x, y) in pts {
            fill_circle(cv, x, y, 4.0, color);
            fill_circle(cv, x, y, 2.0, th.color("palette.panel"));
        }
    }

    fn paint_cell(&self, cv: &mut Canvas, text: &mut Text, t: usize, s: usize, r: R, hover: f32) {
        let th = theme::current();
        let fg = th.color("palette.text");
        let Some(p) = self.lch.clip(t, s) else {
            fill_rrect(cv, r.0, r.1, r.2, r.3, 7.0, fade(fg, 0.02 + 0.05 * hover));
            icon::draw(cv, "ui/plus", r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 12.0, fade(fg, 0.2 + 0.4 * hover));
            return;
        };
        let st = self.shown.launch.get(t).copied().unwrap_or_default();
        let (playing, queued) = (st.playing == Some(s as u16), st.queued == Some(s as u16));
        if self.sel == Sel::Lch(t, s) {
            fill_rrect(cv, r.0 - 1.0, r.1 - 1.0, r.2 + 2.0, r.3 + 2.0, 8.0, fg);
        }
        let color = track_color(self.lch.tracks[t].color);
        let k = if playing { 0.45 } else if queued { 0.32 } else { 0.18 };
        // On the board as the clips of the song; what plays is the brightest.
        let k = if self.on_board { if playing { 1.0 } else { 0.72 } } else { k };
        let fg = if self.on_board { lite_ui::loom::hex(DARK) } else { fg };
        fill_rrect(cv, r.0, r.1, r.2, r.3, 7.0, mix(th.color("palette.panel"), color, (k + 0.06 * hover).min(1.0)));
        text.draw_fit(cv, &p.title, r.0 + 34.0, r.1 + r.3 / 2.0 + 4.5, 12.5, Weight::Medium, fg, r.2 - if p.own_sound { 58.0 } else { 42.0 });
        if p.own_sound {
            icon::draw(cv, crate::views::OWN, r.0 + r.2 - 13.0, r.1 + r.3 / 2.0, 13.0, fg);
        }
        if queued || st.stopping && playing {
            fill_rrect(cv, r.0 + 8.0, r.1 + r.3 - 4.0, r.2 - 16.0, 2.0, 1.0, if self.on_board { fg } else { th.color("palette.accent") });
        }
    }

    /* ── editor ── */

    /// The notes over the lines of the grid that was chosen.
    fn paint_roll(&self, cv: &mut Canvas, text: &mut Text, p: &TrackConfig, notes: &[Note], hot: Option<usize>) {
        let th = theme::current();
        let (r, unit) = (self.roll(), self.unit());
        let ((w, h), step_w, line) = (r.size(), r.cell.0, th.color("control.separator"));
        lite_ui::canvas::clipped(cv, (0.0, 0.0, w, h), |cv| {
            for i in 0..=(p.steps as f64 / unit).ceil() as usize {
                bar(cv, (i as f64 * unit) as f32 * step_w, 0.0, 1.0, h, fade(line, 0.35));
            }
            for beat in 0..=p.steps / 4 {
                bar(cv, beat as f32 * 4.0 * step_w, 0.0, 1.0, h, line);
            }
            if let Some(s) = self.shown.step {
                fill_rect(cv, s as f32 * step_w, 0.0, step_w, h, fade(th.color("palette.accent"), 0.12));
            }
            // In beats: its own lines are those of the beats and the bars.
            let beats = PianoRoll { steps: p.steps.div_ceil(4) as usize, cell: (step_w * 4.0, r.cell.1), ..r };
            let in_beats: Vec<Note> = notes.iter().map(|n| Note { step: n.step / 4.0, length: n.length / 4.0, pitch: n.pitch }).collect();
            if !self.is_hits() {
                return beats.paint(cv, text, &in_beats, None, hot, |d| edit::is_black(d, &p.tuning), |d| edit::degree_label(d, &p.tuning));
            }
            beats.paint(cv, text, &[], None, None, |row| row % 2 == 0, |_| String::new());
            let kit = self.voice().filter(|v| v.kind == "drumkit");
            for (i, n) in notes.iter().enumerate() {
                let (x, y, w, h) = r.rect(n);
                let c = track_color(kit.map_or(self.voice as u32, |v| v.pads.get(15 - n.pitch as usize).map_or(0, |p| crate::views::pad_color(&p.kind))));
                fill_rrect(cv, x, y, w, h, 4.0_f32.min(w / 2.0), if hot == Some(i) { mix(c, th.color("palette.text"), 0.2) } else { c });
            }
        });
    }

    /// A row for each voice of a clip with several drums.
    fn paint_steps(&self, cv: &mut Canvas, text: &mut Text) {
        let Some(p) = self.pattern() else { return };
        let (g, unit) = (self.grid(), self.unit());
        // The hits once, not per cell.
        let row = |v: &VoiceConfig| {
            if unit == 1.0 && edit::is_melodic(&v.kind) {
                return edit::cells(&v.rhythm, p.steps);
            }
            let mut on = vec![false; g.steps];
            for at in edit::starts(v, p.steps) {
                if let Some(c) = on.get_mut((at / unit + 0.02).max(0.0) as usize) {
                    *c = true;
                }
            }
            on
        };
        let on: Vec<Vec<bool>> = p.voices.iter().map(row).collect();
        g.paint(cv, text, None, self.hover_cell, |row, step| {
            let hit = on.get(row).and_then(|r| r.get(step)).copied().unwrap_or(false);
            (hit.then(|| track_color(row as u32)), String::new())
        });
        if let Some(s) = self.shown.step {
            fill_rect(cv, s as f32 * self.step_w(), 0.0, self.step_w(), g.size().1, fade(theme::current().color("palette.text"), 0.12));
        }
    }

    /// The selected voice's notes as the roll shows them.
    pub fn roll_notes(&self) -> Vec<Note> {
        let (Some(p), Some(v)) = (self.pattern(), self.voice()) else { return Vec::new() };
        let bar = |n: &NoteOverride| Note { step: n.at() as f32, length: n.steps() as f32, pitch: self.pitch_of(v, n) };
        if v.notes.is_empty() || edit::is_one_drum(v) && !v.rhythm.trim().is_empty() {
            // As they will be written out.
            return rhythm_hits(&v.rhythm, p.steps).into_iter().map(|step| if v.kind == "drumkit" { NoteOverride { step, ..NoteOverride::default() } } else { NoteOverride { step, degree: v.degree, octave: v.octave, ..NoteOverride::default() } }).map(|n| bar(&n)).collect();
        }
        v.notes.iter().map(bar).collect()
    }

    /* ── patches ── */

    fn paint_cables(&self, cv: &mut Canvas, r: R) {
        let th = theme::current();
        let Some(p) = self.patch() else { return };
        // A sheet of dots, only where it is painted.
        let (clip, step) = (cv.clip(), 22.0f32);
        let dot = fade(th.color("palette.text"), 0.1);
        let from = |a: f32, b: f32| ((a.max(b) - b) / step).floor().max(0.0) as i32;
        for j in from(clip.1, r.1)..=from((clip.1 + clip.3).min(r.1 + r.3), r.1) {
            for i in from(clip.0, r.0)..=from((clip.0 + clip.2).min(r.0 + r.2), r.0) {
                fill_rect(cv, r.0 + i as f32 * step + 10.0, r.1 + j as f32 * step + 10.0, 1.0, 1.0, dot);
            }
        }
        let heard = self.maker.wave.iter().any(|x| x.abs() > 1e-4);
        for c in &p.cables {
            let find = |id: &str| p.modules.iter().position(|m| m.id == id);
            let (Some(a), Some(b)) = (find(&c.from.0), find(&c.to.0)) else { continue };
            let (_, outs) = Studio::ports(&p.modules[a].kind);
            let (ins, _) = Studio::ports(&p.modules[b].kind);
            let (Some(o), Some(i)) = (outs.iter().position(|p| p.0 == c.from.1), ins.iter().position(|p| p.0 == c.to.1)) else { continue };
            if let (Some(p), Some(q)) = (self.port_at(a, o, false), self.port_at(b, i, true)) {
                cable(cv, p, q, cable_color(ins[i].1), heard.then_some(self.maker.flow));
            }
        }
        if let Some(Drag::Cable { module, port, input, to }) = &self.drag {
            if let Some(p) = self.port_at(*module, *port, *input) {
                let (a, b) = if *input { (*to, p) } else { (p, *to) };
                cable(cv, a, b, th.color("palette.accent"), None);
            }
        }
    }

    /// The whole patch, and the part on screen.
    fn paint_map(&self, cv: &mut Canvas, r: R) {
        let th = theme::current();
        let fg = th.color("palette.text");
        fill_rrect(cv, r.0, r.1, r.2, r.3, 8.0, fade(fg, 0.05));
        let v = self.view(V::Build);
        let Some(all) = v.items.first().map(|i| i.r) else { return };
        let k = (r.2 / all.2.max(1.0), r.3 / all.3.max(1.0));
        let small = |x: R| (r.0 + x.0 * k.0, r.1 + x.1 * k.1, (x.2 * k.0).max(2.0), (x.3 * k.1).max(2.0));
        for i in &v.items {
            if let Kind::Module(m) = i.kind {
                let s = small(i.r);
                let kind = self.patch().and_then(|p| p.modules.get(m as usize)).map_or("", |m| m.kind.as_str());
                fill_rrect(cv, s.0, s.1, s.2, s.3, 2.0, fade(dot_color(crate::maker::module_color(kind)), 0.7));
            }
        }
        let s = small((v.sx.offset(), v.sy.offset(), v.area.2.min(all.2), v.area.3.min(all.3)));
        fill_rrect(cv, s.0, s.1, s.2, s.3, 4.0, fade(fg, 0.12));
    }

    /// An equalizer: what plays, the curve over it, a dot for each band.
    fn paint_curve(&self, cv: &mut Canvas, text: &mut Text, s: Slot, r: R, hover: f32) {
        use lite_studio_core::scope;
        let th = theme::current();
        let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
        fill_rrect(cv, r.0, r.1, r.2, r.3, 8.0, fade(fg, 0.05 + 0.02 * hover));
        for (hz, l) in [(100.0, "100"), (1000.0, "1k"), (10_000.0, "10k")] {
            let x = r.0 + r.2 * scope::place_of(hz) as f32;
            bar(cv, x, r.1, 1.0, r.3, fade(fg, 0.07));
            text.draw_fit(cv, l, x + 4.0, r.1 + r.3 - 6.0, 10.0, Weight::Regular, fade(muted, 0.8), 40.0);
        }
        let y_of = |db: f64| curve_y(r, db);
        bar(cv, r.0, y_of(0.0), r.2, 1.0, fade(fg, 0.12));
        let Some(e) = self.effect(s) else { return };
        let c = fade(dot_color(device("eq")), if e.bypass { 0.35 } else { 1.0 });
        if self.scope_of(s).is_some() {
            // Tilted by three decibels an octave: music looks level.
            let n = self.spectrum.levels.len();
            let w = r.2 / n as f32;
            for (i, l) in self.spectrum.levels.iter().enumerate().filter(|(_, l)| **l > scope::FLOOR) {
                let octaves = (scope::hz_at((i as f64 + 0.5) / n as f64) / 1000.0).log2() as f32;
                let h = ((l + 3.0 * octaves + 78.0) / 72.0).clamp(0.0, 1.0) * (r.3 - 4.0);
                if h > 0.5 {
                    bar(cv, r.0 + i as f32 * w, r.1 + r.3 - h, w, h, fade(c, 0.22));
                }
            }
        }
        let get = |k: &str| self.eq_value(s, k);
        let pts: Vec<(f32, f32)> = (0..=(r.2 / 2.0) as usize)
            .map(|i| {
                let x = i as f32 * 2.0;
                (r.0 + x, y_of(lite_studio_core::dsp::fx::eq_response_db(get, scope::hz_at((x / r.2) as f64), 48_000.0)))
            })
            .collect();
        polyline(cv, &pts, 2.0, c);
        let held = match self.drag {
            Some(Drag::Curve { slot, band, .. }) if slot == s => Some(band),
            _ => None,
        };
        for (i, (x, y)) in self.eq_dots(s, r).into_iter().enumerate() {
            let on = held == Some(i);
            fill_circle(cv, x, y, if on { 8.0 } else { 6.0 }, th.color("palette.panel"));
            fill_circle(cv, x, y, if on { 6.5 } else { 4.5 }, c);
        }
    }

    fn paint_module(&self, cv: &mut Canvas, text: &mut Text, i: usize, r: R, hover: f32) {
        let Some(m) = self.patch().and_then(|p| p.modules.get(i)) else { return };
        let th = theme::current();
        let fg = th.color("palette.text");
        let ring = if self.maker.module == Some(i) { th.color("palette.accent") } else { fade(fg, 0.12 + 0.15 * hover) };
        fill_rrect(cv, r.0 - 1.0, r.1 - 1.0, r.2 + 2.0, r.3 + 2.0, 11.0, ring);
        fill_rrect(cv, r.0, r.1, r.2, r.3, 10.0, mix(th.color("palette.panel"), fg, 0.05));
        let c = dot_color(crate::maker::module_color(&m.kind));
        fill_circle(cv, r.0 + 14.0, r.1 + 14.0, 4.0, if m.off { fade(c, 0.35) } else { c });
        let room = r.2 - if self.patch_zoom() < 0.9 { 28.0 } else { 74.0 };
        let size = if self.patch_zoom() < 0.6 { 10.5 } else { 12.5 };
        text.draw_fit(cv, &crate::views::module_label(&m.kind), r.0 + 24.0, r.1 + 14.0 + size * 0.38, size, Weight::Medium, if m.off { th.color("palette.muted") } else { fg }, room);
    }

    pub fn meter(&self, m: M) -> &Meter {
        static REST: std::sync::LazyLock<Meter> = std::sync::LazyLock::new(Meter::default);
        self.meters.get(&m).unwrap_or(&REST)
    }

    /// Whether the editor's preview is what plays.
    pub fn previews_pattern(&self) -> bool {
        self.previewing == Preview::Pattern
    }
}

fn cable_color(ctrl: bool) -> Color {
    track_color(if ctrl { 5 } else { 1 })
}

/// A cable; `flow`: how far what runs in it is.
fn cable(cv: &mut Canvas, a: (f32, f32), b: (f32, f32), c: Color, flow: Option<f32>) {
    let bend = ((b.0 - a.0).abs() / 2.0).clamp(24.0, 90.0);
    let (p, q) = ((a.0 + bend, a.1), (b.0 - bend, b.1));
    let mut pb = PathBuilder::new();
    pb.move_to(a.0, a.1);
    pb.cubic_to(p.0, p.1, q.0, q.1, b.0, b.1);
    if let Some(path) = pb.finish() {
        for (width, by) in [(7.0, 0.13), (2.2, 0.9)] {
            let st = Stroke { width, line_cap: LineCap::Round, ..Stroke::default() };
            cv.stroke_path(&path, &canvas::paint(fade(c, by)), &st, Transform::identity(), None);
        }
    }
    let Some(flow) = flow else { return };
    for i in 0..3 {
        let t = (flow + i as f32 / 3.0).fract();
        let (u, s) = (1.0 - t, [1.0, 3.0, 3.0, 1.0]);
        let w = [s[0] * u * u * u, s[1] * u * u * t, s[2] * u * t * t, s[3] * t * t * t];
        let at = |k: [f32; 4]| k.iter().zip(w).map(|(k, w)| k * w).sum::<f32>();
        fill_circle(cv, at([a.0, p.0, q.0, b.0]), at([a.1, p.1, q.1, b.1]), 2.6, mix(c, Color::WHITE, 0.55));
    }
}

/// A line whichever way it goes.
fn ribbon(cv: &mut Canvas, pts: &[(f32, f32)], width: f32, c: Color) {
    let mut pb = PathBuilder::new();
    for (i, p) in pts.iter().enumerate() {
        if i == 0 { pb.move_to(p.0, p.1) } else { pb.line_to(p.0, p.1) }
    }
    if let Some(p) = pb.finish() {
        cv.stroke_path(&p, &canvas::paint(c), &Stroke { width, line_cap: LineCap::Round, ..Stroke::default() }, Transform::identity(), None);
    }
}

/// Where `db` stands on an equalizer's curve: the most a band gives is a
/// little under the top.
pub fn curve_y(r: R, db: f64) -> f32 {
    r.1 + r.3 * (0.5 - (db / 54.0) as f32).clamp(0.02, 0.98)
}

pub fn polyline(cv: &mut Canvas, pts: &[(f32, f32)], width: f32, c: Color) {
    let clip = cv.clip();
    let mut pb = PathBuilder::new();
    // Only the stretches that touch the damaged area.
    for w in pts.windows(2) {
        if w[1].0 >= clip.0 - 2.0 && w[0].0 <= clip.0 + clip.2 + 2.0 {
            pb.move_to(w[0].0, w[0].1);
            pb.line_to(w[1].0, w[1].1);
        }
    }
    if let Some(p) = pb.finish() {
        cv.stroke_path(&p, &canvas::paint(c), &Stroke { width, line_cap: LineCap::Round, ..Stroke::default() }, Transform::identity(), None);
    }
}

/// A small rectangle on whole pixels: a clip has hundreds of them, and those
/// need no anti-aliasing.
pub fn bar(cv: &mut Canvas, x: f32, y: f32, w: f32, h: f32, c: Color) {
    let (x0, y0) = (x.round(), y.round());
    fill_rect(cv, x0, y0, ((x + w).round() - x0).max(1.0), ((y + h).round() - y0).max(1.0), c);
}

fn fade_line(cv: &mut Canvas, r: R, w: f32, left: bool, c: Color) {
    let (top, bottom) = (r.1 + 2.0, r.1 + r.3 - 2.0);
    let pts = if left { [(r.0, bottom), (r.0 + w, top)] } else { [(r.0 + r.2 - w, top), (r.0 + r.2, bottom)] };
    polyline(cv, &pts, 1.0, c);
}

/// A file's waveform from `from` to `to` (shares of it) in `r`: a bar per two
/// pixels, only where it is damaged.
fn paint_wave(cv: &mut Canvas, r: R, peaks: &[(f32, f32)], from: f32, to: f32, gain: f32, c: Color) {
    if peaks.is_empty() || r.2 <= 0.0 {
        return;
    }
    let clip = cv.clip();
    let x0 = ((clip.0 - r.0).max(0.0) / 2.0).floor() as i32;
    let x1 = ((clip.0 + clip.2 - r.0).min(r.2) / 2.0).ceil() as i32;
    let mid = r.1 + r.3 / 2.0;
    let at = |x: f32| ((from + (to - from) * x / r.2) * peaks.len() as f32).max(0.0) as usize;
    for i in x0..x1 {
        let x = i as f32 * 2.0;
        let (a, b) = (at(x), at(x + 2.0));
        if a >= peaks.len() {
            break;
        }
        let v = peaks[a..b.clamp(a + 1, peaks.len())].iter().fold(0.0f32, |m, p| m.max(p.1).max(-p.0));
        let h = (v * gain).min(1.0) * r.3;
        fill_rect(cv, r.0 + x, mid - h / 2.0, 1.5, h.max(1.0), c);
    }
}
