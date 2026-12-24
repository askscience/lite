//! The Battery menu (the part of LiteAura's `batteryMenu.js` a netbook has): the
//! charge as the figure, its state and the time left under it, the brightness of the
//! screen and of the keyboard, and the power mode where a service offers one
//! (power-profiles-daemon). Without a battery the figure is the brightness.

use lite_core::bus;
use lite_core::system::Backlight;
use lite_sys::power::{self, Battery};
use lite_sys::profiles::{self, Profiles};
use lite_ui::hudmenu::{Figure, Line, Part, Round, Slide};
use lite_ui::i18n;

use crate::menu::{Menu, Out, Shared};

const SLIDER: u32 = 1;
const KEYBOARD: u32 = 2;
/// The round button: the settings of the screen.
const SETTINGS: u32 = 3;
/// The power modes, from here on.
const MODE: u32 = 10;

pub struct BatteryMenu {
    battery: Option<Battery>,
    backlight: Option<Backlight>,
    /// Brightness as last read or set: reading it can be an ACPI call of tens of ms.
    bright: f32,
    /// The keyboard's light and its level.
    keys: Option<(Backlight, f32)>,
    modes: Shared<Option<Profiles>>,
    /// The slider held.
    drag: Option<u32>,
}

impl BatteryMenu {
    pub fn new() -> BatteryMenu {
        BatteryMenu { battery: None, backlight: Backlight::find(), bright: 0.0, keys: None, modes: Shared::default(), drag: None }
    }

    fn set(&mut self, slider: u32, v: f32) -> Out {
        if slider == KEYBOARD {
            if let Some((b, level)) = &mut self.keys {
                b.set(v);
                *level = v;
            }
        } else if let Some(b) = &self.backlight {
            b.set(v);
            self.bright = v;
        }
        Out::Repaint
    }

    fn modes(&self) -> Option<Profiles> {
        self.modes.get().flatten()
    }
}

fn percent(level: f32) -> String {
    (level * 100.0).round().to_string()
}

/// "3 h 20", "20 min".
fn duration(secs: u64) -> String {
    match (secs / 3600, secs / 60 % 60) {
        (0, m) => format!("{m} min"),
        (h, m) => format!("{h} h {m:02}"),
    }
}

/// The figure of a battery.
fn charge(b: &Battery) -> Figure {
    let state = i18n::t(if b.charging {
        "battery.charging"
    } else if b.full {
        "battery.full"
    } else if b.plugged {
        "battery.pluggedIn"
    } else {
        "battery.onBattery"
    });
    let time = b.seconds.map(|s| i18n::tf(if b.charging { "battery.timeToFull" } else { "battery.timeLeft" }, &[("duration", &duration(s))]));
    let sub = match time {
        // The time left says it is on battery.
        Some(t) if !b.charging && !b.plugged => t,
        Some(t) => format!("{state} · {t}"),
        None => state.to_string(),
    };
    Figure { value: b.percent.to_string(), unit: "%".into(), warn: b.low(), sub, ..Figure::default() }
}

fn slide(id: u32, icon: &'static str, name: &'static str, level: f32) -> [Part; 2] {
    let name = i18n::t(name).to_string();
    [Part::Heading(name.clone(), Vec::new()), Part::Slide(Slide { id, icon, name, value: level, readout: percent(level), ..Slide::default() })]
}

impl Menu for BatteryMenu {
    fn parts(&mut self) -> Vec<Part> {
        let settings = |icon, on| vec![Round { id: SETTINGS, icon, name: i18n::t("hud.settings").into(), on, disabled: false }];
        let mut v = vec![Part::Figure(match &self.battery {
            Some(b) => Figure { buttons: settings(b.icon(), b.charging), ..charge(b) },
            None => {
                let (value, unit) = if self.backlight.is_some() { (percent(self.bright), "%") } else { (i18n::t("battery.label").to_string(), "") };
                Figure { value, unit: unit.into(), off: self.backlight.is_none(), sub: i18n::t("battery.none").into(), buttons: settings("ui/brightness", false), ..Figure::default() }
            }
        })];
        if self.backlight.is_some() {
            v.extend(slide(SLIDER, "ui/brightness", "plugin.image.dial.brightness", self.bright));
        } else {
            v.push(Part::Heading(i18n::t("plugin.image.dial.brightness").into(), Vec::new()));
            v.push(Part::Note(i18n::t("settings.power.screenBacklightUnavailable").into()));
        }
        if let Some((_, level)) = &self.keys {
            v.extend(slide(KEYBOARD, "ui/keyboard", "settings.power.keyboardBacklight", *level));
        }
        if let Some(m) = self.modes() {
            v.push(Part::Heading(i18n::t("power.mode").into(), Vec::new()));
            for (i, name) in m.have.iter().enumerate() {
                let (title, icon) = mode(name);
                let selected = *name == m.active;
                v.push(Part::Row(Line { id: MODE + i as u32, icon, title: i18n::t(title).into(), selected, action: !selected, ..Line::default() }));
            }
        }
        v
    }

    fn press(&mut self, id: u32, at: Option<f32>) -> Out {
        if let Some(at) = at {
            self.drag = Some(id);
            return self.set(id, at);
        }
        if id == SETTINGS {
            bus::send_or_start("lite-settings", "open display");
            return Out::Close;
        }
        let Some(mode) = self.modes().and_then(|m| m.have.get(id.checked_sub(MODE)? as usize).copied()) else { return Out::None };
        self.modes.action("battery", mode.into(), String::new(), move || profiles::set(mode).map(Some));
        Out::None
    }

    fn drag(&mut self, at: f32) -> Out {
        match self.drag {
            Some(id) => self.set(id, at),
            None => Out::None,
        }
    }

    fn release(&mut self, at: f32) -> Out {
        match self.drag.take() {
            Some(id) => self.set(id, at),
            None => Out::None,
        }
    }

    fn open(&mut self) {
        self.battery = power::battery();
        self.bright = self.backlight.as_ref().map(|b| b.get()).unwrap_or(0.0);
        self.keys = Backlight::keyboard().map(|b| {
            let level = b.get();
            (b, level)
        });
        // The service may have to start: the panel does not wait for it.
        self.modes.action("battery", "read".into(), String::new(), || Ok(Some(profiles::read())));
    }

    fn toasts(&mut self) -> Vec<(String, bool)> {
        self.modes.take_results()
    }

    fn close(&mut self) {
        self.drag = None;
    }
}

/// The name and the icon of a power mode.
fn mode(profile: &str) -> (&'static str, &'static str) {
    match profile {
        "power-saver" => ("power.saver", "ui/moon"),
        "performance" => ("power.performance", "ui/speed"),
        _ => ("power.balanced", "ui/contrast"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_says_what_the_battery_does() {
        i18n::load_str(include_str!("../i18n/en.json"), None);
        let mut b = Battery { percent: 62, seconds: Some(12_000), ..Battery::default() };
        assert_eq!((charge(&b).value.as_str(), charge(&b).sub.as_str(), charge(&b).warn), ("62", "3 h 20 left", false));
        b.percent = 9;
        assert!(charge(&b).warn);
        b.charging = true;
        b.seconds = Some(1200);
        assert_eq!(charge(&b).sub, "Charging · 20 min to full");
        b = Battery { percent: 100, full: true, plugged: true, ..Battery::default() };
        assert_eq!(charge(&b).sub, "Full");
    }

    #[test]
    fn a_machine_without_a_battery_or_a_light_still_has_a_menu() {
        let mut m = BatteryMenu { battery: None, backlight: None, bright: 0.0, keys: None, modes: Shared::default(), drag: None };
        let v = m.parts();
        assert!(matches!(&v[..], [Part::Figure(f), Part::Heading(..), Part::Note(_)] if f.off));
    }
}
