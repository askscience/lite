//! The Sound menu (LiteAura's `audioMenu.js`): the output volume as the hero,
//! then the output, the input and the apps that play, each with its mute button and
//! slider, and the devices.
//!
//! The mixer is lite-sys's: a sound server through `pactl`, else ALSA's kernel
//! controls. While the menu is open it watches the mixer, so a change made
//! anywhere (keys, another app) shows at once; nothing runs while it is closed.

use std::time::{Duration, Instant};

use lite_core::bus;
use lite_sys::mixer::{Mixer, Node, Status, Target, Watch};
use lite_ui::hudmenu::{Figure, Line, Part, Round, Slide};
use lite_ui::i18n;

use crate::menu::{figure, Menu, Out};

const SINK_MUTE: u32 = 1;
const SINK_SLIDER: u32 = 2;
const SOURCE_MUTE: u32 = 3;
const SOURCE_SLIDER: u32 = 4;
/// The round button beside the figure: the output again.
const HERO_MUTE: u32 = 5;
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
    /// The glyphs of the apps that have played, by their label: Lite's own have one.
    glyphs: Vec<(String, Option<&'static str>)>,
    drag: Option<Track>,
    last_set: Instant,
}

impl Sound {
    pub fn new() -> Sound {
        Sound { mixer: None, status: None, watch: None, glyphs: Vec::new(), drag: None, last_set: Instant::now() }
    }

    fn read(&mut self) {
        if let Some(m) = &self.mixer {
            let s = m.status();
            for n in &s.apps {
                if !self.glyphs.iter().any(|g| g.0 == n.label) {
                    self.glyphs.push((n.label.clone(), glyph(&n.label)));
                }
            }
            self.status = Some(s);
        }
    }

    fn node(&self, t: Target) -> Option<Node> {
        self.status.as_ref().and_then(|s| s.current(t).cloned())
    }

    /// Sets the volume of `t` to `at` (0 to 1) of its range.
    fn set(&mut self, t: Track, at: f32, commit: bool) -> Out {
        let node = match t {
            Track::Device(t) => self.node(t),
            Track::App(i) => self.status.as_ref().and_then(|s| s.apps.get(i).cloned()),
        };
        let Some(node) = node else { return Out::None };
        let max = node.max.max(1) as f32;
        let pct = (at * max).round() as u32;
        // A sound server's volume is a process start: at most one every 80 ms.
        let pactl = matches!(self.mixer, Some(Mixer::Pactl));
        if commit || !pactl || self.last_set.elapsed() > Duration::from_millis(80) {
            if let Some(m) = &self.mixer {
                let r = match t {
                    // ALSA's volume does it itself.
                    Track::Device(t) if node.muted && pactl => m.set_volume(t, &node, pct).and_then(|()| m.set_mute(t, &node, false)),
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

/// The glyph beside a slider: what the device is, or that it is muted. The figure says how
/// loud it is.
fn icon(n: &Node, t: Target) -> &'static str {
    if n.muted { n.icon(t) } else { n.device_icon(t) }
}

/// The glyph of the Lite app called `label` on the sound server.
fn glyph(label: &str) -> Option<&'static str> {
    // The menu holds static names: those of the apps that make sound.
    const APPS: &[(&str, &str)] = &[
        // What lite-audio plays through a sound server.
        ("lite", "ui/music"),
        ("music", "ui/music"),
        ("browser", "ui/globe"),
        ("video", "ui/video"),
        ("studio", "ui/arranger"),
        ("chat", "ui/message-circle"),
        ("clock", "hud/clock"),
        ("voice", "ui/mic"),
    ];
    let l = label.to_lowercase();
    let own = l.strip_prefix("lite-").or(l.strip_prefix("lite ")).unwrap_or(&l);
    let own = own.split(['-', ' ']).next().unwrap_or("");
    APPS.iter().find(|a| a.0 == own).map(|a| a.1)
}

impl Menu for Sound {
    fn parts(&mut self) -> Vec<Part> {
        let Some(s) = &self.status else {
            return vec![figure(i18n::t("hud.sound"), "", i18n::t("audio.loading").into(), true)];
        };
        let sink = s.current(Target::Sink);
        if !s.available {
            let why = if s.reason.is_empty() { i18n::t("audio.unavailable").to_string() } else { s.reason.clone() };
            return vec![figure(i18n::t("hud.sound"), "", why, true)];
        }
        let mute = |n: &Node, id: u32| {
            let name = i18n::t(if n.muted { "plugin.music.action.unmute" } else { "plugin.music.action.mute" }).to_string();
            Round { id, icon: icon(n, Target::Sink), name, on: n.muted, disabled: false }
        };
        let mut v = vec![match sink {
            None => figure(i18n::t("audio.noOutputs"), "", s.server.clone(), true),
            Some(n) => {
                let (value, unit) = if n.muted { (i18n::t("audio.muted").to_string(), "") } else { (n.volume.to_string(), "%") };
                Part::Figure(Figure { value, unit: unit.into(), off: n.muted, sub: n.label.clone(), buttons: vec![mute(n, HERO_MUTE)], ..Figure::default() })
            }
        }];
        let slide = |n: &Node, t: Target, ids: (u32, u32)| Slide {
            id: ids.1,
            icon: icon(n, t),
            name: i18n::t(if n.muted { "plugin.music.action.unmute" } else { "plugin.music.action.mute" }).to_string(),
            lead: Some(ids.0),
            value: n.volume as f32 / n.max.max(1) as f32,
            readout: n.volume.to_string(),
            quiet: n.muted,
            over: !n.muted && n.volume > 100,
            disabled: !n.has_volume,
            ..Slide::default()
        };
        for (t, title, ids) in [(Target::Sink, "audio.output", (SINK_MUTE, SINK_SLIDER)), (Target::Source, "audio.input", (SOURCE_MUTE, SOURCE_SLIDER))] {
            if let Some(n) = s.current(t) {
                v.push(Part::Heading(i18n::t(title).into(), Vec::new()));
                v.push(Part::Slide(slide(n, t, ids)));
            }
        }
        // The apps that play, each with its own volume.
        if !s.apps.is_empty() {
            v.push(Part::Heading(i18n::t("plugins.factApps").into(), Vec::new()));
            for (i, n) in s.apps.iter().enumerate() {
                let mut line = slide(n, Target::Sink, (APP_MUTE + i as u32, APP_SLIDER + i as u32));
                line.over = false;
                line.disabled = false;
                match self.glyphs.iter().find(|g| g.0 == n.label).and_then(|g| g.1) {
                    Some(icon) => line.icon = icon,
                    // One whose icon says nothing has its name over the slider.
                    None => line.caption = n.label.clone(),
                }
                v.push(Part::Slide(line));
            }
        }
        if s.sinks.len() + s.sources.len() > 0 {
            v.push(Part::Heading(i18n::t("plugin.scanprint.section.devices").into(), Vec::new()));
            for (t, list, base) in [(Target::Sink, &s.sinks, SINK_ROW), (Target::Source, &s.sources, SOURCE_ROW)] {
                for (i, n) in list.iter().enumerate() {
                    let selected = s.current(t).is_some_and(|c| c.id == n.id);
                    v.push(Part::Row(Line { id: base + i as u32, icon: n.device_icon(t), title: n.label.clone(), selected, action: !selected, ..Line::default() }));
                }
            }
        }
        v
    }

    fn press(&mut self, id: u32, at: Option<f32>) -> Out {
        let Some(m) = &self.mixer else { return Out::None };
        let s = self.status.clone().unwrap_or_default();
        let at = at.unwrap_or(0.0);
        let r = match id {
            SINK_MUTE | SOURCE_MUTE | HERO_MUTE => {
                let t = if id == SOURCE_MUTE { Target::Source } else { Target::Sink };
                match s.current(t) {
                    Some(n) => m.set_mute(t, n, !n.muted),
                    None => Ok(()),
                }
            }
            SINK_SLIDER | SOURCE_SLIDER => {
                let t = Track::Device(if id == SINK_SLIDER { Target::Sink } else { Target::Source });
                self.drag = Some(t);
                return self.set(t, at, false);
            }
            id if id >= APP_SLIDER => {
                let t = Track::App((id - APP_SLIDER) as usize);
                self.drag = Some(t);
                return self.set(t, at, false);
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
                let name = list.get((id % 100) as usize).map(|n| n.label.clone()).unwrap_or_default();
                Out::Toast(i18n::tf("audio.switched", &[("target", i18n::t(target)), ("name", &name)]), false)
            }
            Ok(()) => Out::Repaint,
            Err(e) => Out::Toast(if e.is_empty() { i18n::t("audio.setMuteFailed").to_string() } else { e }, true),
        }
    }

    fn drag(&mut self, at: f32) -> Out {
        match self.drag {
            Some(t) => self.set(t, at, false),
            None => Out::None,
        }
    }

    fn release(&mut self, at: f32) -> Out {
        match self.drag.take() {
            Some(t) => self.set(t, at, true),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, volume: u32) -> Node {
        Node { id: id.into(), label: id.into(), volume, max: 100, has_volume: true, ..Node::default() }
    }

    fn kinds(v: &[Part]) -> String {
        v.iter()
            .map(|p| match p {
                Part::Figure(_) => 'F',
                Part::Heading(..) => 'h',
                Part::Slide(_) => 's',
                Part::Row(_) => 'r',
                _ => '?',
            })
            .collect()
    }

    #[test]
    fn the_menu_follows_the_mixer() {
        let mut m = Sound::new();
        assert_eq!(kinds(&m.parts()), "F", "nothing is known yet");
        let mut speaker = node("Speaker", 64);
        speaker.default = true;
        let s = Status { available: true, sinks: vec![speaker, node("Headphones", 20)], sources: vec![node("Mic", 40)], apps: vec![node("lite-music", 80), node("Firefox", 55)], ..Status::default() };
        m.status = Some(s.clone());
        m.glyphs = s.apps.iter().map(|n| (n.label.clone(), glyph(&n.label))).collect();
        let v = m.parts();
        assert_eq!(kinds(&v), "Fhshshsshrrr");
        let Part::Figure(f) = &v[0] else { panic!() };
        assert_eq!((f.value.as_str(), f.unit.as_str(), f.sub.as_str(), f.off), ("64", "%", "Speaker", false));
        // An app of Lite is known by its icon, another one by its name.
        assert!(matches!(&v[6], Part::Slide(s) if s.icon == "ui/music" && s.caption.is_empty()));
        assert!(matches!(&v[7], Part::Slide(s) if s.caption == "Firefox"));
        assert!(matches!(&v[9], Part::Row(l) if l.selected && !l.action));
        // Muted: the level stays, quiet.
        m.status.as_mut().unwrap().sinks[0].muted = true;
        let v = m.parts();
        assert!(matches!(&v[0], Part::Figure(f) if f.off && f.unit.is_empty() && f.buttons[0].on));
        assert!(matches!(&v[2], Part::Slide(s) if s.quiet && s.readout == "64"));
        // No sound at all: why, and nothing to press.
        m.status = Some(Status { reason: "no card".into(), ..Status::default() });
        assert!(matches!(&m.parts()[..], [Part::Figure(f)] if f.sub == "no card" && f.buttons.is_empty()));
    }
}
