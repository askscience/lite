//! The Sound menu (LiteAura's `audioMenu.js`): the output volume as the hero,
//! then the output and input, each with its mute button, slider and devices.
//!
//! The mixer is lite-sys's: a sound server through `pactl`, else ALSA's kernel
//! controls. While the menu is open it watches the mixer, so a change made
//! anywhere (keys, another app) shows at once; nothing runs while it is closed.

use std::time::{Duration, Instant};

use lite_core::bus;
use lite_sys::mixer::{Mixer, Node, Status, Target, Watch};
use lite_ui::hudmenu::{self, Hero, Row};
use lite_ui::{i18n, Canvas, Text, R};

use crate::menu::{Menu, Out, Paint};

const SINK_MUTE: u32 = 1;
const SINK_SLIDER: u32 = 2;
const SOURCE_MUTE: u32 = 3;
const SOURCE_SLIDER: u32 = 4;
const SINK_ROW: u32 = 100;
const SOURCE_ROW: u32 = 200;
const APP_MUTE: u32 = 300;
const APP_SLIDER: u32 = 400;

/// Whose volume a slider is.
#[derive(Clone, Copy, PartialEq)]
enum Track {
    Device(Target),
    /// By its place in [`Status::apps`].
    App(usize),
}

pub struct Sound {
    mixer: Option<Mixer>,
    status: Option<Status>,
    watch: Option<Watch>,
    zones: Vec<(R, u32)>,
    tracks: Vec<(Track, f32, f32)>,
    drag: Option<Track>,
    last_set: Instant,
}

impl Sound {
    pub fn new() -> Sound {
        Sound { mixer: None, status: None, watch: None, zones: Vec::new(), tracks: Vec::new(), drag: None, last_set: Instant::now() }
    }

    fn read(&mut self) {
        if let Some(m) = &self.mixer {
            self.status = Some(m.status());
        }
    }

    fn node(&self, t: Target) -> Option<Node> {
        self.status.as_ref().and_then(|s| s.current(t).cloned())
    }

    fn rows(&self, t: Target) -> usize {
        self.status.as_ref().map(|s| if t == Target::Sink { s.sinks.len() } else { s.sources.len() }).unwrap_or(0)
    }

    fn set_from_x(&mut self, t: Track, x: f32, commit: bool) -> Out {
        let Some(&(_, x0, x1)) = self.tracks.iter().find(|(w, _, _)| *w == t) else { return Out::None };
        let node = match t {
            Track::Device(t) => self.node(t),
            Track::App(i) => self.status.as_ref().and_then(|s| s.apps.get(i).cloned()),
        };
        let Some(node) = node else { return Out::None };
        let max = node.max.max(1) as f32;
        let pct = (((x - x0) / (x1 - x0)).clamp(0.0, 1.0) * max).round() as u32;
        // A sound server's volume is a process start: at most one every 80 ms.
        let pactl = matches!(self.mixer, Some(Mixer::Pactl));
        if commit || !pactl || self.last_set.elapsed() > Duration::from_millis(80) {
            if let Some(m) = &self.mixer {
                let r = match t {
                    Track::Device(t) => m.set_volume(t, &node, pct),
                    Track::App(_) => m.set_app_volume(&node, pct),
                };
                if let Err(e) = r {
                    return Out::Toast(e, true);
                }
            }
            self.last_set = Instant::now();
            bus::status_changed();
        }
        if let Some(s) = self.status.as_mut() {
            let list = match t {
                Track::Device(Target::Sink) => &mut s.sinks,
                Track::Device(Target::Source) => &mut s.sources,
                Track::App(_) => &mut s.apps,
            };
            if let Some(n) = list.iter_mut().find(|n| n.id == node.id) {
                n.volume = pct;
                // Moving a device's slider unmutes it; an app keeps its own mute.
                n.muted &= matches!(t, Track::App(_));
            }
        }
        if commit {
            self.read();
        }
        Out::Repaint
    }
}

fn label(n: &Node) -> String {
    n.label.clone()
}

impl Menu for Sound {
    fn width(&self) -> f32 {
        hudmenu::WIDTH
    }

    fn height(&mut self, _text: &Text, max: f32) -> f32 {
        let mut h = hudmenu::PAD * 2.0 + hudmenu::HERO_H;
        match &self.status {
            Some(s) if s.available => {
                for t in [Target::Sink, Target::Source] {
                    let n = self.rows(t);
                    if n == 0 && t == Target::Source {
                        continue;
                    }
                    h += hudmenu::GAP + hudmenu::LABEL_H + hudmenu::SLIDER_H + n as f32 * hudmenu::ROW_H;
                }
                h += s.apps.len() as f32 * (hudmenu::LABEL_H + hudmenu::SLIDER_H);
            }
            _ => h += hudmenu::NOTE_H,
        }
        h.min(max)
    }

    fn paint(&mut self, cv: &mut Canvas, p: &mut Paint, r: R) {
        self.zones.clear();
        self.tracks.clear();
        hudmenu::popup(cv, r, lite_core::theme::c("panel.card"));
        let (x, w) = (r.0 + hudmenu::PAD, r.2 - 2.0 * hudmenu::PAD);
        let mut y = r.1 + hudmenu::PAD;
        let bottom = r.1 + r.3 - hudmenu::PAD;
        let Some(s) = self.status.clone() else {
            hudmenu::hero(cv, p.text, x, y, w, &Hero { value: i18n::t("hud.sound"), is_text: true, off: true, icon: "ui/volume", icon_on: false, warn: false, hint: "", switch: None, switch_disabled: false });
            hudmenu::note(cv, p.text, x, y + hudmenu::HERO_H, w, i18n::t("audio.loading"));
            return;
        };
        let sink = s.current(Target::Sink).cloned();
        let (value, is_text, off) = match &sink {
            None => (i18n::t("audio.noOutputs").to_string(), true, true),
            Some(n) if n.muted => (i18n::t("audio.muted").to_string(), true, true),
            Some(n) => (format!("{}%", n.volume), false, false),
        };
        let hint = if !s.available {
            s.reason.clone()
        } else {
            [sink.as_ref().map(label).unwrap_or_default(), s.server.clone()].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ")
        };
        let icon = sink.as_ref().map(|n| n.icon(Target::Sink)).unwrap_or("hud/volume-muted");
        hudmenu::hero(cv, p.text, x, y, w, &Hero { value: &value, is_text, off, icon, icon_on: false, warn: false, hint: &hint, switch: None, switch_disabled: false });
        y += hudmenu::HERO_H;
        if !s.available {
            // The reason is the hero's hint.
            hudmenu::note(cv, p.text, x, y, w, i18n::t("audio.unavailable"));
            return;
        }
        for t in [Target::Sink, Target::Source] {
            let list = if t == Target::Sink { &s.sinks } else { &s.sources };
            if list.is_empty() && t == Target::Source {
                continue;
            }
            y += hudmenu::GAP;
            hudmenu::label(cv, p.text, x, y, w, i18n::t(if t == Target::Sink { "audio.output" } else { "audio.input" }), None);
            y += hudmenu::LABEL_H;
            let (mute_id, slider_id, row_base) = if t == Target::Sink { (SINK_MUTE, SINK_SLIDER, SINK_ROW) } else { (SOURCE_MUTE, SOURCE_SLIDER, SOURCE_ROW) };
            if let Some(n) = s.current(t) {
                let max = n.max.max(1) as f32;
                let readout = if n.muted { i18n::t("audio.muted").to_string() } else { n.volume.to_string() };
                let disabled = !n.has_volume;
                let (lead, (x0, x1)) = hudmenu::slider_row(
                    cv,
                    p.text,
                    (x, y, w, hudmenu::SLIDER_H),
                    n.icon(t),
                    (p.hover)(mute_id),
                    n.muted,
                    n.volume as f32 / max,
                    &readout,
                    !n.muted && n.volume > 100,
                    disabled,
                );
                self.zones.push((lead, mute_id));
                if !disabled {
                    self.tracks.push((Track::Device(t), x0, x1));
                    self.zones.push(((x0 - 10.0, y + 6.0, x1 - x0 + 20.0, hudmenu::SLIDER_H - 12.0), slider_id));
                }
            }
            y += hudmenu::SLIDER_H;
            for (i, n) in list.iter().enumerate() {
                if y + hudmenu::ROW_H > bottom {
                    break;
                }
                let rr = (x, y, w, hudmenu::ROW_H);
                let id = row_base + i as u32;
                let current = s.current(t).is_some_and(|c| c.id == n.id);
                let title = label(n);
                hudmenu::row(cv, p.text, rr, &Row { icon: n.device_icon(t), title: &title, selected: current, action: !current, hover: (p.hover)(id), ..Default::default() });
                if !current {
                    self.zones.push((rr, id));
                }
                y += hudmenu::ROW_H;
            }
        }
        // The apps that play, each with its own volume.
        for (i, n) in s.apps.iter().enumerate() {
            if y + hudmenu::LABEL_H + hudmenu::SLIDER_H > bottom + 0.5 {
                break;
            }
            hudmenu::label(cv, p.text, x, y, w, &n.label, None);
            y += hudmenu::LABEL_H;
            let (mute, slider) = (APP_MUTE + i as u32, APP_SLIDER + i as u32);
            let readout = if n.muted { i18n::t("audio.muted").to_string() } else { n.volume.to_string() };
            let r = (x, y, w, hudmenu::SLIDER_H);
            let (lead, (x0, x1)) = hudmenu::slider_row(cv, p.text, r, n.icon(Target::Sink), (p.hover)(mute), n.muted, n.volume as f32 / n.max.max(1) as f32, &readout, false, false);
            self.zones.push((lead, mute));
            self.tracks.push((Track::App(i), x0, x1));
            self.zones.push(((x0 - 10.0, y + 6.0, x1 - x0 + 20.0, hudmenu::SLIDER_H - 12.0), slider));
            y += hudmenu::SLIDER_H;
        }
    }

    fn zones(&self) -> &[(R, u32)] {
        &self.zones
    }

    fn press(&mut self, id: u32, x: f32, _y: f32) -> Out {
        let Some(m) = &self.mixer else { return Out::None };
        let s = self.status.clone().unwrap_or_default();
        let r = match id {
            SINK_MUTE | SOURCE_MUTE => {
                let t = if id == SINK_MUTE { Target::Sink } else { Target::Source };
                match s.current(t) {
                    Some(n) => m.set_mute(t, n, !n.muted),
                    None => Ok(()),
                }
            }
            SINK_SLIDER | SOURCE_SLIDER => {
                let t = Track::Device(if id == SINK_SLIDER { Target::Sink } else { Target::Source });
                self.drag = Some(t);
                return self.set_from_x(t, x, false);
            }
            id if id >= APP_SLIDER => {
                let t = Track::App((id - APP_SLIDER) as usize);
                self.drag = Some(t);
                return self.set_from_x(t, x, false);
            }
            id if id >= APP_MUTE => match s.apps.get((id - APP_MUTE) as usize) {
                Some(n) => m.set_app_mute(n, !n.muted),
                None => Ok(()),
            },
            id if id >= SOURCE_ROW => match s.sources.get((id - SOURCE_ROW) as usize) {
                Some(n) => m.set_default(Target::Source, n).map(|_| ()),
                None => Ok(()),
            },
            id if id >= SINK_ROW => match s.sinks.get((id - SINK_ROW) as usize) {
                Some(n) => m.set_default(Target::Sink, n).map(|_| ()),
                None => Ok(()),
            },
            _ => Ok(()),
        };
        bus::status_changed();
        self.read();
        match r {
            Ok(()) if (SINK_ROW..APP_MUTE).contains(&id) => {
                let (target, list) = if id >= SOURCE_ROW { ("audio.input", &s.sources) } else { ("audio.output", &s.sinks) };
                let name = list.get((id % 100) as usize).map(label).unwrap_or_default();
                Out::Toast(i18n::tf("audio.switched", &[("target", i18n::t(target)), ("name", &name)]), false)
            }
            Ok(()) => Out::Repaint,
            Err(e) => Out::Toast(if e.is_empty() { i18n::t("audio.setMuteFailed").to_string() } else { e }, true),
        }
    }

    fn drag(&mut self, x: f32) -> Out {
        match self.drag {
            Some(t) => self.set_from_x(t, x, false),
            None => Out::None,
        }
    }

    fn release(&mut self, x: f32) -> Out {
        match self.drag.take() {
            Some(t) => self.set_from_x(t, x, true),
            None => Out::None,
        }
    }

    fn open(&mut self) {
        if self.mixer.is_none() {
            self.mixer = Some(Mixer::open());
        }
        self.read();
        self.watch = self.mixer.as_ref().and_then(Mixer::watch);
    }

    fn close(&mut self) {
        self.watch = None;
        self.drag = None;
    }

    fn fd(&self) -> Option<std::os::fd::BorrowedFd<'_>> {
        use std::os::fd::AsFd;
        self.watch.as_ref().map(|w| w.as_fd())
    }

    fn fd_ready(&mut self) -> bool {
        match self.watch.as_mut().map(Watch::drain) {
            Some(Some(true)) if self.drag.is_none() => {
                self.read();
                true
            }
            Some(None) => {
                self.watch = None;
                false
            }
            _ => false,
        }
    }
}
