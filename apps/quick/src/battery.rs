//! The Battery menu (the part of LiteAura's `batteryMenu.js` a netbook has): the
//! charge as the hero, its state and the time left under it, and the screen
//! brightness. Without a battery the hero is the brightness.

use lite_core::system::Backlight;
use lite_sys::power::{self, Battery};
use lite_ui::hudmenu::{self, Hero};
use lite_ui::{i18n, Canvas, Text, R};

use crate::menu::{Menu, Out, Paint};

const SLIDER: u32 = 1;

pub struct BatteryMenu {
    battery: Option<Battery>,
    backlight: Option<Backlight>,
    /// Brightness as last read or set: reading it can be an ACPI call of tens of ms.
    bright: f32,
    zones: Vec<(R, u32)>,
    track: (f32, f32),
    drag: bool,
}

impl BatteryMenu {
    pub fn new() -> BatteryMenu {
        BatteryMenu { battery: None, backlight: Backlight::find(), bright: 0.0, zones: Vec::new(), track: (0.0, 1.0), drag: false }
    }

    fn set(&mut self, x: f32) -> Out {
        let v = ((x - self.track.0) / (self.track.1 - self.track.0)).clamp(0.0, 1.0);
        if let Some(b) = &self.backlight {
            b.set(v);
            self.bright = v;
        }
        Out::Repaint
    }
}

impl Menu for BatteryMenu {
    fn width(&self) -> f32 {
        hudmenu::WIDTH
    }

    fn height(&mut self, _text: &Text, max: f32) -> f32 {
        let body = if self.backlight.is_some() { hudmenu::GAP + hudmenu::LABEL_H + hudmenu::SLIDER_H } else { hudmenu::NOTE_H };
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
        if self.backlight.is_none() {
            hudmenu::note(cv, p.text, x, y, w, i18n::t("settings.power.screenBacklightUnavailable"));
            return;
        }
        y += hudmenu::GAP;
        hudmenu::label(cv, p.text, x, y, w, i18n::t("settings.power.screenBrightness"), None);
        y += hudmenu::LABEL_H;
        let readout = (self.bright * 100.0).round().to_string();
        let (_, track) = hudmenu::slider_row(cv, p.text, (x, y, w, hudmenu::SLIDER_H), "ui/brightness", 0.0, false, self.bright, &readout, false, false);
        self.track = track;
        self.zones.push(((track.0 - 10.0, y + 6.0, track.1 - track.0 + 20.0, hudmenu::SLIDER_H - 12.0), SLIDER));
    }

    fn zones(&self) -> &[(R, u32)] {
        &self.zones
    }

    fn press(&mut self, id: u32, x: f32, _y: f32) -> Out {
        if id == SLIDER {
            self.drag = true;
            return self.set(x);
        }
        Out::None
    }

    fn drag(&mut self, x: f32) -> Out {
        if self.drag {
            self.set(x)
        } else {
            Out::None
        }
    }

    fn release(&mut self, x: f32) -> Out {
        if std::mem::take(&mut self.drag) {
            self.set(x)
        } else {
            Out::None
        }
    }

    fn open(&mut self) {
        self.battery = power::battery();
        self.bright = self.backlight.as_ref().map(|b| b.get()).unwrap_or(0.0);
    }

    fn close(&mut self) {
        self.drag = false;
    }
}
