//! The state of the machine, small, on top of the thread: the time, the volume, the
//! network, the battery and the way out. A press opens the menu Lite already has.

use std::cell::OnceCell;

use lite_core::apps::{self, App};
use lite_core::{status, system};
use lite_ui::canvas::fill_rrect;
use lite_ui::color::rgba;
use lite_ui::text::baseline;
use lite_ui::{i18n, icon, Canvas, Text, Weight, R};

const HIGH: f32 = 40.0;
const SIDE: f32 = 34.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Sound,
    Network,
    Battery,
    Power,
}

#[derive(Clone, Debug)]
pub struct Button {
    pub kind: Kind,
    pub icon: &'static str,
    pub label: String,
    pub area: R,
}

impl Button {
    /// The app and the message that open its menu, under the button.
    pub fn command(&self) -> Option<(&'static str, String)> {
        let r = self.area;
        let menu = |m: &str| Some(("lite-quick", format!("toggle {m} {} {}", r.0 as i32, r.2 as i32)));
        match self.kind {
            Kind::Sound => menu("sound"),
            Kind::Network => menu("network"),
            Kind::Battery => menu("battery"),
            Kind::Power => Some(("lite-power", "open".into())),
        }
    }
}

#[derive(Default)]
pub struct Strip {
    buttons: Vec<Button>,
    hover: Option<Kind>,
    clock: String,
    /// The network in use, and the one of home when it is known.
    pub network: Option<String>,
    pub home: Option<String>,
    programs: OnceCell<Vec<App>>,
}

impl Strip {
    /// Reads the state again.
    pub fn read(&mut self) {
        let mut v = Vec::new();
        if let Some((level, muted)) = system::volume() {
            v.push((Kind::Sound, status::volume_icon(level, muted), String::new()));
        }
        let wifi = system::wifi_quality();
        self.network = wifi.as_ref().and_then(|(iface, _)| system::wifi_ssid(iface));
        v.push((Kind::Network, status::wifi_icon(wifi.map(|w| w.1)), String::new()));
        if let Some((percent, charging)) = status::battery() {
            v.push((Kind::Battery, status::battery_icon(percent, charging), format!("{percent}%")));
        }
        v.push((Kind::Power, "ui/power", String::new()));
        self.clock = chrono::Local::now().format("%H:%M").to_string();
        self.buttons = lay_out(v);
        // Apps that came or went are found at the next search.
        self.programs = OnceCell::new();
    }

    pub fn programs(&self) -> &[App] {
        self.programs.get_or_init(|| apps::load(i18n::language()))
    }

    pub fn at(&self, x: f32, y: f32) -> Option<&Button> {
        self.buttons.iter().find(|b| lite_ui::inside(b.area, x, y))
    }

    /// True when another button is under the pointer.
    pub fn hover(&mut self, x: f32, y: f32) -> bool {
        let on = self.at(x, y).map(|b| b.kind);
        std::mem::replace(&mut self.hover, on) != on
    }

    pub fn paint(&self, cv: &mut Canvas, text: &mut Text) {
        if !cv.visible(0.0, 0.0, cv.width() as f32, HIGH) {
            return;
        }
        let ink = rgba(196, 201, 214, 1.0);
        text.draw(cv, &self.clock, 24.0, baseline(6.0, SIDE, 14.0), 14.0, Weight::Medium, ink);
        for b in &self.buttons {
            let (x, y, w, h) = b.area;
            let on = self.hover == Some(b.kind);
            if on {
                fill_rrect(cv, x, y, w, h, h / 2.0, rgba(40, 44, 58, 1.0));
            }
            let c = if on { rgba(245, 246, 250, 1.0) } else { ink };
            icon::draw(cv, b.icon, x + SIDE / 2.0, y + h / 2.0, 18.0, c);
            text.draw(cv, &b.label, x + SIDE - 4.0, baseline(y, h, 13.0), 13.0, Weight::Regular, c);
        }
    }
}

/// From the right edge of the thread, the last one outermost.
fn lay_out(v: Vec<(Kind, &'static str, String)>) -> Vec<Button> {
    let mut right = crate::WIDTH as f32 - 14.0;
    let mut out: Vec<Button> = v
        .into_iter()
        .rev()
        .map(|(kind, icon, label)| {
            let w = if label.is_empty() { SIDE } else { SIDE + 8.0 + label.len() as f32 * 7.5 };
            right -= w;
            let area = (right, 6.0, w, SIDE);
            right -= 2.0;
            Button { kind, icon, label, area }
        })
        .collect();
    out.reverse();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_stand_side_by_side() {
        let b = lay_out(vec![(Kind::Sound, "a", String::new()), (Kind::Battery, "b", "100%".into()), (Kind::Power, "c", String::new())]);
        assert!(b.windows(2).all(|w| w[0].area.0 + w[0].area.2 < w[1].area.0));
        let last = b.last().unwrap();
        assert_eq!(last.area.0 + last.area.2, crate::WIDTH as f32 - 14.0);
        assert_eq!(b[0].command().unwrap().0, "lite-quick");
    }
}
