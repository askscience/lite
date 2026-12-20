//! lite-quick: the quick panel under the bar's status button.
//!
//! Wi-Fi network and signal, brightness and volume sliders (the speaker mutes),
//! battery when one is in use, and a button that opens the settings.
//!
//! `lite-quick open|close|toggle` controls the running panel (or starts it open).

use std::time::{Duration, Instant};

use lite_core::overlay::Overlay;
use lite_core::theme::{accent, c, card, dim, fg, n};
use lite_core::{bus, status, system};
use lite_ui::i18n;
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::canvas::{fill_circle, fill_rrect};
use lite_ui::{icon, icons, inside, keys, widgets, Canvas, Key, Text, Weight, R};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Slider {
    Brightness,
    Volume,
}

/// What a point of the panel does when clicked.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Hit {
    Slider(Slider),
    Mute,
    OpenSettings,
}

struct View {
    text: Text,
    hits: Vec<(R, Hit)>,
    tracks: Vec<(Slider, f32, f32)>,
    panel: Option<R>,
    fx: Fades<Hit>,
    wifi: Option<(String, f32)>,
    ssid: Option<String>,
    battery: Option<(u32, bool)>,
    backlight: Option<system::Backlight>,
    /// Brightness as last read or set: reading it can be an ACPI call of tens of ms.
    bright: f32,
    volume: Option<(f32, bool)>,
}

impl View {
    fn read(&mut self) {
        self.wifi = system::wifi_quality();
        self.ssid = self.wifi.as_ref().and_then(|(iface, _)| system::wifi_ssid(iface));
        self.battery = status::battery();
        self.bright = self.backlight.as_ref().map(|b| b.get()).unwrap_or(0.0);
        self.volume = system::volume();
    }

    fn slider(&mut self, cv: &mut Canvas, x0: f32, x1: f32, cy: f32, value: f32, which: Slider, active: bool) {
        widgets::slider(cv, x0, x1, cy, value, active);
        self.tracks.push((which, x0, x1));
        self.hits.push(((x0 - 10.0, cy - 16.0, x1 - x0 + 20.0, 32.0), Hit::Slider(which)));
    }

    fn paint(&mut self, cv: &mut Canvas) {
        self.hits.clear();
        self.tracks.clear();
        let w = cv.width() as f32;
        let pw = 320.0;
        let bat = self.battery;
        // No brightness row without a backlight to drive (e.g. on simpledrm).
        let bright_row = if self.backlight.is_some() { 44.0 } else { 0.0 };
        let ph = 16.0 + 56.0 + 12.0 + bright_row + 44.0 + if bat.is_some() { 40.0 } else { 0.0 } + 8.0 + 36.0 + 12.0;
        let r = (w - 12.0 - pw, 6.0, pw, ph);
        card(cv, r);
        self.panel = Some(r);
        let (x, mut y) = (r.0 + 16.0, r.1 + 16.0);
        let inner = pw - 32.0;

        // Wi-Fi card.
        let wifi = self.wifi.clone();
        fill_rrect(cv, x, y, inner, 56.0, 12.0, c("panel.tile"));
        let linked = wifi.is_some();
        fill_circle(cv, x + 28.0, y + 28.0, 18.0, if linked { c("panel.icon_on") } else { c("panel.icon_off") });
        let glyph = status::wifi_icon(wifi.as_ref().map(|(_, q)| *q));
        icon::draw(cv, glyph, x + 28.0, y + 28.0, 20.0, if linked { accent() } else { dim() });
        self.text.draw(cv, i18n::t("lite.quick.wifi"), x + 56.0, y + 25.0, 14.0, Weight::Medium, c("panel.label"));
        let sub = match (&self.ssid, &wifi) {
            (Some(s), Some(_)) => s.clone(),
            _ => i18n::t("lite.quick.offline").to_string(),
        };
        let sub = self.text.fit(&sub, 12.0, Weight::Regular, inner - 110.0);
        self.text.draw(cv, &sub, x + 56.0, y + 43.0, 12.0, Weight::Regular, dim());
        if let Some((_, q)) = wifi {
            let pct = format!("{}%", (q * 100.0).round());
            let tw = self.text.width(&pct, 12.0, Weight::Regular);
            self.text.draw(cv, &pct, x + inner - 14.0 - tw, y + 34.0, 12.0, Weight::Regular, dim());
        }
        y += 56.0 + 12.0;

        // Brightness.
        if self.backlight.is_some() {
            let row_cy = y + 22.0;
            icons::brightness(cv, x + 12.0, row_cy, 20.0, fg());
            let v = self.bright;
            self.slider(cv, x + 40.0, x + inner - 8.0, row_cy, v, Slider::Brightness, true);
            y += 44.0;
        }

        // Volume (the speaker mutes).
        let row_cy = y + 22.0;
        let (vol, muted) = self.volume.unwrap_or((0.0, true));
        let mute_r = (x - 4.0, row_cy - 16.0, 32.0, 32.0);
        widgets::highlight(cv, mute_r, 10.0, n("panel.hover"), self.fx.get(Hit::Mute));
        icon::draw(cv, status::volume_icon(vol, muted), x + 12.0, row_cy, 20.0, fg());
        self.hits.push((mute_r, Hit::Mute));
        if self.volume.is_some() {
            self.slider(cv, x + 40.0, x + inner - 8.0, row_cy, vol, Slider::Volume, !muted);
        }
        y += 44.0;

        if let Some((cap, charging)) = bat {
            let label = format!(
                "{} {}%{}",
                i18n::t("lite.quick.battery"),
                cap,
                if charging { format!(", {}", i18n::t("lite.quick.charging")) } else { String::new() }
            );
            icon::draw(cv, status::battery_icon(cap, charging), x + 12.0, y + 22.0, 20.0, fg());
            self.text.draw(cv, &label, x + 40.0, y + 26.0, 13.0, Weight::Regular, dim());
            y += 40.0;
        }

        // Settings button, bottom right.
        y += 8.0;
        let gb = (x + inner - 36.0, y, 36.0, 36.0);
        let hv = self.fx.get(Hit::OpenSettings);
        let mut button = c("panel.button");
        button.set_alpha((button.alpha() * (1.0 + hv)).min(1.0));
        fill_rrect(cv, gb.0, gb.1, gb.2, gb.3, 18.0, button);
        icons::settings(cv, gb.0 + 18.0, gb.1 + 18.0, 20.0, fg());
        self.hits.push((gb, Hit::OpenSettings));
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.iter().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }
}

struct Quick {
    ov: Overlay,
    v: View,
    drag: Option<Slider>,
    last_volume_set: Instant,
    fx_running: bool,
}

impl Quick {
    fn open(&mut self, cx: &mut Cx<Self>) {
        if !self.ov.is_open() {
            self.v.read();
            self.v.fx.reset();
            self.ov.open(cx);
        }
    }

    fn set_slider(&mut self, cx: &mut Cx<Self>, which: Slider, x: f32, final_value: bool) {
        let Some(&(_, x0, x1)) = self.v.tracks.iter().find(|(s, _, _)| *s == which) else { return };
        let v = ((x - x0) / (x1 - x0)).clamp(0.0, 1.0);
        match which {
            Slider::Brightness => {
                if let Some(b) = &self.v.backlight {
                    b.set(v);
                    self.v.bright = v;
                }
            }
            Slider::Volume => {
                // amixer is a process start: at most one every 80 ms while dragging.
                if final_value || self.last_volume_set.elapsed() > Duration::from_millis(80) {
                    system::set_volume(v);
                    self.last_volume_set = Instant::now();
                    bus::status_changed();
                }
                self.v.volume = Some((v, false));
            }
        }
        // Only the slider row changes while dragging.
        if let (Some(id), Some(&(r, _))) = (self.ov.id, self.v.hits.iter().find(|(_, h)| *h == Hit::Slider(which))) {
            cx.mark_area(id, lite_ui::geom::inflate(r, 4.0));
        }
    }

    fn click(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        match self.v.hit_at(x, y) {
            Some(Hit::Slider(s)) => {
                self.drag = Some(s);
                self.set_slider(cx, s, x, false);
            }
            Some(Hit::Mute) => {
                system::toggle_mute();
                self.v.volume = system::volume();
                bus::status_changed();
                if let Some(id) = self.ov.id {
                    cx.mark(id);
                }
            }
            Some(Hit::OpenSettings) => {
                // The settings panel opens; it closes this one (one panel at a time).
                bus::send_or_start(bus::SETTINGS, "open");
            }
            None => {
                if !self.v.panel.is_some_and(|r| inside(r, x, y)) {
                    self.ov.close(cx);
                }
            }
        }
    }
}

impl App for Quick {
    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        let v = &mut self.v;
        self.ov.paint(cv, |cv| v.paint(cv));
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if !self.ov.is(id) || !self.ov.is_open() {
            return;
        }
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                if let Some(d) = self.drag {
                    return self.set_slider(cx, d, x, false);
                }
                let h = self.v.hit_at(x, y);
                self.v.fx.hover(h);
            }
            Pointer::Leave => {
                self.v.fx.hover(None);
            }
            Pointer::Press { button: BTN_LEFT, x, y } => self.click(cx, x, y),
            Pointer::Release { button: BTN_LEFT, x, .. } => {
                if let Some(d) = self.drag.take() {
                    self.set_slider(cx, d, x, true);
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if k.code == keys::code::ESC {
            self.ov.close(cx);
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        match msg {
            "open" => self.open(cx),
            "close" => self.ov.close(cx),
            "toggle" if self.ov.is_open() => self.ov.close(cx),
            "toggle" => self.open(cx),
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        self.ov.tick(cx);
        let running = self.v.fx.running();
        self.fx_running = !running.is_empty();
        if let Some(id) = self.ov.id.filter(|_| self.ov.is_open() && !self.ov.cpu_fade()) {
            for h in running {
                for (r, _) in self.v.hits.iter().filter(|(_, x)| *x == h) {
                    cx.mark_area(id, lite_ui::geom::inflate(*r, 2.0));
                }
            }
        }
    }

    fn animating(&self, id: Id) -> bool {
        self.ov.is(id) && (self.ov.animating() || self.fx_running)
    }
}

fn main() {
    // The shell theme keys and built-in themes, before anything draws.
    lite_core::theme::init();
    i18n::load("lite-quick", include_str!("../i18n/en.json"));
    let start_open = bus::panel_command_line(bus::QUICK);
    app::run(bus::QUICK, |cx: &mut Cx<Quick>| {
        let mut q = Quick {
            ov: Overlay::new("lite-quick", "panel.backdrop"),
            v: View {
                text: Text::new(),
                hits: Vec::new(),
                tracks: Vec::new(),
                panel: None,
                fx: Fades::default(),
                wifi: None,
                ssid: None,
                battery: None,
                backlight: system::Backlight::find(),
                bright: 0.0,
                volume: None,
            },
            drag: None,
            last_volume_set: Instant::now(),
            fx_running: false,
        };
        if start_open {
            q.open(cx);
        }
        q
    });
}
