//! The Battery menu (the part of LiteAura's `batteryMenu.js` a netbook has): the
//! charge as the hero, its state and the time left under it, the brightness of the
//! screen and of the keyboard, and the power mode where a service offers one
//! (power-profiles-daemon). Without a battery the hero is the brightness.

use lite_core::system::Backlight;
use lite_sys::power::{self, Battery};
use lite_ui::hudmenu::{self, Hero};
use lite_sys::profiles::{self, Profiles};
use lite_ui::{i18n, widgets, Canvas, Text, R};

use crate::menu::{Menu, Out, Paint, Shared};

const SLIDER: u32 = 1;
const KEYBOARD: u32 = 2;
/// The power modes, from here on.
const MODE: u32 = 10;
const MODES_H: f32 = 32.0;

pub struct BatteryMenu {
    battery: Option<Battery>,
    backlight: Option<Backlight>,
    /// Brightness as last read or set: reading it can be an ACPI call of tens of ms.
    bright: f32,
    /// The keyboard's light and its level.
    keys: Option<(Backlight, f32)>,
    modes: Shared<Option<Profiles>>,
    zones: Vec<(R, u32)>,
    /// The sliders' tracks: the screen's, the keyboard's.
    tracks: [(f32, f32); 2],
    /// The slider held.
    drag: Option<u32>,
}

impl BatteryMenu {
    pub fn new() -> BatteryMenu {
        BatteryMenu { battery: None, backlight: Backlight::find(), bright: 0.0, keys: None, modes: Shared::default(), zones: Vec::new(), tracks: [(0.0, 1.0); 2], drag: None }
    }

    fn set(&mut self, slider: u32, x: f32) -> Out {
        let t = self.tracks[(slider == KEYBOARD) as usize];
        let v = ((x - t.0) / (t.1 - t.0)).clamp(0.0, 1.0);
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

    /// A slider with its label; returns where the next part goes.
    #[allow(clippy::too_many_arguments)]
    fn slider(&mut self, cv: &mut Canvas, p: &mut Paint, x: f32, mut y: f32, w: f32, id: u32, label: &str, icon: &str, level: f32) -> f32 {
        y += hudmenu::GAP;
        hudmenu::label(cv, p.text, x, y, w, label, None);
        y += hudmenu::LABEL_H;
        let readout = (level * 100.0).round().to_string();
        let (_, track) = hudmenu::slider_row(cv, p.text, (x, y, w, hudmenu::SLIDER_H), icon, 0.0, false, level, &readout, false, false);
        self.tracks[(id == KEYBOARD) as usize] = track;
        self.zones.push(((track.0 - 10.0, y + 6.0, track.1 - track.0 + 20.0, hudmenu::SLIDER_H - 12.0), id));
        y + hudmenu::SLIDER_H
    }
}

impl Menu for BatteryMenu {
    fn width(&self) -> f32 {
        hudmenu::WIDTH
    }

    fn height(&mut self, _text: &Text, max: f32) -> f32 {
        let slider = hudmenu::GAP + hudmenu::LABEL_H + hudmenu::SLIDER_H;
        let mut body = if self.backlight.is_some() { slider } else { hudmenu::NOTE_H };
        if self.keys.is_some() {
            body += slider;
        }
        if self.modes().is_some() {
            body += hudmenu::GAP + hudmenu::LABEL_H + MODES_H + hudmenu::GAP;
        }
        (hudmenu::PAD * 2.0 + hudmenu::HERO_H + body).min(max)
    }

    fn paint(&mut self, cv: &mut Canvas, p: &mut Paint, r: R) {
        self.zones.clear();
        hudmenu::popup(cv, r, lite_core::theme::c("panel.card"));
        let (x, w) = (r.0 + hudmenu::PAD, r.2 - 2.0 * hudmenu::PAD);
        let mut y = r.1 + hudmenu::PAD;
        let bright_pct = format!("{}%", (self.bright * 100.0).round());
        match &self.battery {
            Some(b) => {
                let state = if b.charging {
                    i18n::t("battery.charging")
                } else if b.full {
                    i18n::t("battery.full")
                } else if b.plugged {
                    i18n::t("battery.pluggedIn")
                } else {
                    i18n::t("battery.onBattery")
                };
                let time = b.seconds.map(|s| {
                    let d = power::duration_text(s);
                    i18n::tf(if b.charging { "battery.timeToFull" } else { "battery.timeLeft" }, &[("duration", &d)])
                });
                let hint = [Some(state.to_string()), time].into_iter().flatten().collect::<Vec<_>>().join(" · ");
                let value = format!("{}%", b.percent);
                hudmenu::hero(cv, p.text, x, y, w, &Hero { value: &value, is_text: false, off: false, icon: b.icon(), icon_on: b.charging, warn: b.low(), hint: &hint, switch: None, switch_disabled: false });
            }
            None => {
                let (value, is_text) = if self.backlight.is_some() { (bright_pct.clone(), false) } else { (i18n::t("battery.label").to_string(), true) };
                hudmenu::hero(cv, p.text, x, y, w, &Hero { value: &value, is_text, off: false, icon: "ui/brightness", icon_on: false, warn: false, hint: i18n::t("battery.none"), switch: None, switch_disabled: false });
            }
        }
        y += hudmenu::HERO_H;
        if self.backlight.is_some() {
            y = self.slider(cv, p, x, y, w, SLIDER, i18n::t("settings.power.screenBrightness"), "ui/brightness", self.bright);
        } else {
            hudmenu::note(cv, p.text, x, y, w, i18n::t("settings.power.screenBacklightUnavailable"));
            y += hudmenu::NOTE_H;
        }
        if let Some(level) = self.keys.as_ref().map(|k| k.1) {
            y = self.slider(cv, p, x, y, w, KEYBOARD, i18n::t("settings.power.keyboardBacklight"), "ui/keyboard", level);
        }
        if let Some(m) = self.modes() {
            y += hudmenu::GAP;
            hudmenu::label(cv, p.text, x, y, w, i18n::t("power.mode"), None);
            y += hudmenu::LABEL_H;
            let labels: Vec<&str> = m.have.iter().map(|n| mode_label(n)).collect();
            let chosen = m.have.iter().position(|n| *n == m.active).unwrap_or(usize::MAX);
            let rects = widgets::segmented(cv, p.text, (x + 6.0, y, w - 12.0, MODES_H), &labels, chosen, |i| (p.hover)(MODE + i as u32));
            self.zones.extend(rects.into_iter().zip(MODE..));
        }
    }

    fn zones(&self) -> &[(R, u32)] {
        &self.zones
    }

    fn press(&mut self, id: u32, x: f32, _y: f32) -> Out {
        if id == SLIDER || id == KEYBOARD {
            self.drag = Some(id);
            return self.set(id, x);
        }
        let Some(mode) = self.modes().and_then(|m| m.have.get(id.checked_sub(MODE)? as usize).copied()) else { return Out::None };
        self.modes.action("battery", mode.into(), String::new(), move || profiles::set(mode).map(Some));
        Out::None
    }

    fn drag(&mut self, x: f32) -> Out {
        match self.drag {
            Some(id) => self.set(id, x),
            None => Out::None,
        }
    }

    fn release(&mut self, x: f32) -> Out {
        match self.drag.take() {
            Some(id) => self.set(id, x),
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

fn mode_label(profile: &str) -> &'static str {
    i18n::t(match profile {
        "power-saver" => "power.saver",
        "performance" => "power.performance",
        _ => "power.balanced",
    })
}
