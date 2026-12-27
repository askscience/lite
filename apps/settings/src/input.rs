//! Mouse, touchpad, keyboard: LiteAura's Settings › Mouse & touchpad and its physical
//! keyboard on sway ([`lite_core::input`]). Only the devices the machine has show.

use lite_core::input::{self, Input, Now, Pad};
use lite_ui::layout::{Pos, GROUP_GAP};
use lite_ui::{i18n, Canvas};

use crate::{Hit, MenuKind, Slider, Switch, View};

/// The repeat sliders' ends: milliseconds, and letters a second.
const DELAY: (f32, f32) = (150.0, 1000.0);
const RATE: (f32, f32) = (5.0, 60.0);

#[derive(Default)]
pub struct Page {
    set: Input,
    now: Now,
    /// The system's layouts, read with the first menu.
    layouts: Vec<(String, String)>,
}

fn between((a, b): (f32, f32), v: f32) -> f32 {
    ((v - a) / (b - a)).clamp(0.0, 1.0)
}

fn at((a, b): (f32, f32), v: f32) -> f32 {
    a + v * (b - a)
}

/// What the sliders of this page read at `v`; `None` for the other pages' ones.
pub fn readout(s: Slider, v: f32) -> Option<String> {
    match s {
        // The speeds go from -100 to 100, 0 being the device's own.
        Slider::PadSpeed | Slider::MouseSpeed => Some(format!("{:+}", ((v * 2.0 - 1.0) * 100.0).round() as i32).replace("+0", "0")),
        Slider::Delay => Some(format!("{} ms", (at(DELAY, v) / 10.0).round() * 10.0)),
        Slider::Rate => Some(format!("{}", at(RATE, v).round())),
        _ => None,
    }
}

impl Page {
    pub fn show(&mut self) {
        self.set = Input::load();
        self.now = input::now();
        if !self.set.layout.is_empty() && self.layouts.is_empty() {
            self.layouts = input::layouts();
        }
    }

    fn change(&mut self, f: impl FnOnce(&mut Input)) {
        let was = self.set.clone();
        f(&mut self.set);
        if self.set != was {
            if let Err(e) = self.set.save() {
                eprintln!("lite-settings: {}: {e}", input::path().display());
            }
            self.set.apply(&was);
        }
    }

    pub fn is_on(&self, s: Switch) -> bool {
        let (pad, mouse) = (self.now.touchpad.unwrap_or_default(), self.now.mouse.unwrap_or_default());
        match s {
            Switch::Tap => self.set.tap.unwrap_or(pad.tap),
            Switch::PadNatural => self.set.touchpad_natural.unwrap_or(pad.natural),
            Switch::Typing => self.set.typing.unwrap_or(pad.typing),
            Switch::MouseNatural => self.set.mouse_natural.unwrap_or(mouse.natural),
            Switch::LeftHanded => self.set.left_handed.unwrap_or(mouse.left_handed || pad.left_handed),
            _ => false,
        }
    }

    /// Whether `s` was a switch of this page (it is turned then).
    pub fn toggle(&mut self, s: Switch) -> bool {
        let to = Some(!self.is_on(s));
        self.change(|i| match s {
            Switch::Tap => i.tap = to,
            Switch::PadNatural => i.touchpad_natural = to,
            Switch::Typing => i.typing = to,
            Switch::MouseNatural => i.mouse_natural = to,
            Switch::LeftHanded => i.left_handed = to,
            _ => {}
        });
        matches!(s, Switch::Tap | Switch::PadNatural | Switch::Typing | Switch::MouseNatural | Switch::LeftHanded)
    }

    /// A slider of this page let go at `v`.
    pub fn slide(&mut self, s: Slider, v: f32) {
        // A detent in the middle: the device's own speed is easy to find again.
        let speed = if (v - 0.5).abs() < 0.03 { 0.0 } else { ((v * 2.0 - 1.0) * 100.0).round() / 100.0 };
        self.change(|i| match s {
            Slider::PadSpeed => i.touchpad_speed = Some(speed),
            Slider::MouseSpeed => i.mouse_speed = Some(speed),
            Slider::Delay => i.delay = Some((at(DELAY, v) / 10.0).round() as u32 * 10),
            Slider::Rate => i.rate = Some(at(RATE, v).round() as u32),
            _ => {}
        });
    }

    fn title(&self, layout: &str) -> String {
        self.layouts.iter().find(|l| l.0 == layout).map_or_else(|| layout.to_string(), |l| l.1.clone())
    }

    /// A layout select's values, rows and the one chosen now.
    pub fn choices(&mut self, second: bool) -> (Vec<String>, Vec<String>, Option<usize>) {
        if self.layouts.is_empty() {
            self.layouts = input::layouts();
        }
        let none = i18n::t(if second { "settings.manifest.off" } else { "settings.manifest.auto" });
        let chosen = if second { &self.set.second } else { &self.set.layout };
        let mut v = vec![String::new()];
        let mut l = vec![none.to_string()];
        // The other select's layout again would switch to nothing new.
        let other = if second { &self.set.layout } else { &self.set.second };
        for (name, title) in self.layouts.iter().filter(|x| x.0 != *other) {
            v.push(name.clone());
            l.push(title.clone());
        }
        if !chosen.is_empty() && !v.contains(chosen) {
            v.push(chosen.clone());
            l.push(chosen.clone());
        }
        let at = v.iter().position(|x| x == chosen);
        (v, l, at)
    }

    pub fn choose(&mut self, second: bool, v: &str) {
        self.change(|i| {
            if second {
                i.second = v.to_string();
            } else {
                i.layout = v.to_string();
                // With no first layout there is nothing to switch from.
                if v.is_empty() {
                    i.second.clear();
                }
            }
        });
    }
}

impl View {
    /// The mouse and the touchpad, of those there are; returns where they end.
    /// Returns where the next card starts.
    pub fn paint_input(&mut self, cv: &mut Canvas, x: f32, w: f32, mut y: f32) -> f32 {
        let (set, now) = (self.input.set.clone(), self.input.now.clone());
        let speed = |chosen: Option<f32>, p: Pad| (chosen.unwrap_or(p.speed) + 1.0) / 2.0;
        if let Some(p) = now.touchpad {
            y = self.heading(cv, x, y, w, "settings.pointer.touchpad");
            y = self.device_slider(cv, x, y, w, "settings.pointer.speed", speed(set.touchpad_speed, p), Slider::PadSpeed, Pos::First);
            y = self.switch_row(cv, x, y, w, "settings.pointer.tapToClick", "", Switch::Tap, Pos::Middle);
            y = self.switch_row(cv, x, y, w, "settings.pointer.naturalScroll", "", Switch::PadNatural, Pos::Middle);
            y = self.switch_row(cv, x, y, w, "settings.pointer.disableWhileTyping", "", Switch::Typing, if now.mouse.is_none() { Pos::Middle } else { Pos::Last });
            if now.mouse.is_none() {
                y = self.switch_row(cv, x, y, w, "settings.pointer.leftHanded", "", Switch::LeftHanded, Pos::Last);
            }
            y += GROUP_GAP;
        }
        if let Some(p) = now.mouse {
            y = self.heading(cv, x, y, w, "settings.pointer.mouse");
            y = self.device_slider(cv, x, y, w, "settings.pointer.speed", speed(set.mouse_speed, p), Slider::MouseSpeed, Pos::First);
            y = self.switch_row(cv, x, y, w, "settings.pointer.naturalScroll", "", Switch::MouseNatural, Pos::Middle);
            y = self.switch_row(cv, x, y, w, "settings.pointer.leftHanded", "", Switch::LeftHanded, Pos::Last) + GROUP_GAP;
        }
        y
    }

    /// The keyboard that is plugged in, or the computer's own.
    pub fn paint_keyboard(&mut self, cv: &mut Canvas, x: f32, w: f32, mut y: f32) -> f32 {
        let (set, now) = (self.input.set.clone(), self.input.now.clone());
        if let Some((delay, rate)) = now.keyboard {
            let label = |l: &str, none: &str| if l.is_empty() { i18n::t(none).to_string() } else { self.input.title(l) };
            let (first, second) = (label(&set.layout, "settings.manifest.auto"), label(&set.second, "settings.manifest.off"));
            y = self.heading(cv, x, y, w, "settings.keyboard.physical");
            y = self.select_row(cv, x, y, w, "settings.keyboard.hwLayout", "", &first, Hit::KeyLayout(false), MenuKind::KeyLayout(false), Pos::First);
            if !set.layout.is_empty() {
                y = self.select_row(cv, x, y, w, "lite.settings.keyboard.second", i18n::t("lite.settings.keyboard.second.desc"), &second, Hit::KeyLayout(true), MenuKind::KeyLayout(true), Pos::Middle);
            }
            y = self.device_slider(cv, x, y, w, "settings.keyboard.repeatDelay", between(DELAY, set.delay.unwrap_or(delay) as f32), Slider::Delay, Pos::Middle);
            y = self.device_slider(cv, x, y, w, "settings.keyboard.repeatRate", between(RATE, set.rate.unwrap_or(rate) as f32), Slider::Rate, Pos::Last) + GROUP_GAP;
        }
        y
    }

    #[allow(clippy::too_many_arguments)]
    fn device_slider(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32, key: &'static str, v: f32, s: Slider, pos: Pos) -> f32 {
        let shown = readout(s, v).unwrap_or_default();
        self.slider_row(cv, x, y, w, key, "", v, s, &shown, pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sliders_say_what_they_set() {
        let r = |s, v| readout(s, v).unwrap();
        assert_eq!((r(Slider::MouseSpeed, 0.5), r(Slider::MouseSpeed, 1.0), r(Slider::PadSpeed, 0.0)), ("0".into(), "+100".into(), "-100".into()));
        assert_eq!((r(Slider::Delay, 0.0), r(Slider::Rate, 1.0)), ("150 ms".into(), "60".into()));
        assert_eq!(readout(Slider::Volume, 0.5), None);
        assert_eq!(between(DELAY, at(DELAY, 0.25)), 0.25);
    }
}
