//! lite-bar: the top bar.
//!
//! Left: the launcher and chat buttons. Center: the clock. Right: the date, the status
//! button (Wi-Fi, volume, battery: opens the quick panel) and the power button. The
//! button of the open panel stays lit.
//!
//! Messages: `opened <app>` and `closed <app>` (a panel opened or closed), `status`
//! (volume or network changed elsewhere).

use std::time::Duration;

use lite_core::theme::{c, n, BAR_H};
use lite_core::{bus, status, system};
use lite_ui::i18n;
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, LayerSpec, Pointer, BTN_LEFT};
use lite_ui::canvas::{fill_circle, fill_rect, fill_rrect};
use lite_ui::{icons, inside, widgets, Canvas, Text, Weight, R};
use chrono::{DateTime, Datelike, Local, Timelike};

/// The bar's buttons, each opening one app.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Button {
    Launcher,
    Chat,
    Quick,
    Power,
}

impl Button {
    fn app(self) -> &'static str {
        match self {
            Button::Launcher => bus::LAUNCHER,
            Button::Chat => bus::CHAT,
            Button::Quick => bus::QUICK,
            Button::Power => bus::POWER,
        }
    }
}

struct Bar {
    text: Text,
    buttons: Vec<(R, Button)>,
    hover: Option<Button>,
    fx: Fades<Button>,
    fx_running: bool,
    /// The panel app that is open, as the panels report it.
    open: Option<String>,
    wifi: Option<(String, f32)>,
    battery: Option<(u32, bool)>,
    volume: Option<(f32, bool)>,
    minute: u32,
}

impl Bar {
    fn read_status(&mut self) {
        self.wifi = system::wifi_quality();
        self.battery = status::battery();
        self.volume = system::volume();
    }
}

impl App for Bar {
    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        let w = cv.width() as f32;
        let bg = c("bar.background");
        let (fg, dim, icon) = (c("bar.text"), c("bar.date"), c("bar.icon"));
        let (hover, open_k) = (n("bar.hover"), n("bar.open"));
        fill_rect(cv, 0.0, 0.0, w, BAR_H as f32, bg);
        fill_rect(cv, 0.0, BAR_H as f32 - 1.0, w, 1.0, c("bar.border"));
        self.buttons.clear();
        let open = self.open.clone();
        let fx = &self.fx;
        let button_bg = |cv: &mut Canvas, r: R, b: Button| {
            if open.as_deref() == Some(b.app()) {
                widgets::highlight(cv, r, 8.0, open_k, 1.0);
            } else {
                widgets::highlight(cv, r, 8.0, hover, fx.get(b));
            }
        };

        // Launcher button: a 3x3 grid of dots.
        let lb = (6.0, 3.0, 36.0, 24.0);
        button_bg(cv, lb, Button::Launcher);
        let (cx, cy) = (lb.0 + lb.2 / 2.0, lb.1 + lb.3 / 2.0);
        for i in -1..=1 {
            for j in -1..=1 {
                fill_circle(cv, cx + i as f32 * 5.5, cy + j as f32 * 5.5, 1.7, icon);
            }
        }
        self.buttons.push((lb, Button::Launcher));

        // Chat button: shows or hides lite-chat on the left.
        let cb = (lb.0 + lb.2 + 4.0, 3.0, 34.0, 24.0);
        button_bg(cv, cb, Button::Chat);
        icons::chat(cv, cb.0 + cb.2 / 2.0, cb.1 + cb.3 / 2.0 + 1.0, 16.0, icon);
        self.buttons.push((cb, Button::Chat));

        let now = Local::now();
        let time = format!("{:02}:{:02}", now.hour(), now.minute());
        let tw = self.text.width(&time, 14.0, Weight::Medium);
        self.text.draw(cv, &time, ((w - tw) / 2.0).round(), 20.0, 14.0, Weight::Medium, fg);

        // Power button, right edge.
        let pb = (w - 38.0, 3.0, 32.0, 24.0);
        button_bg(cv, pb, Button::Power);
        icons::power(cv, pb.0 + pb.2 / 2.0, pb.1 + pb.3 / 2.0, 15.0, icon);
        self.buttons.push((pb, Button::Power));

        // Status button: Wi-Fi, volume, battery (read once a minute, not per frame).
        let bat = self.battery;
        let bat_label = bat.map(|(c, _)| format!("{c}%"));
        let mut sw = 12.0 + 18.0 + 8.0 + 18.0 + 10.0;
        if let Some(l) = &bat_label {
            sw += 30.0 + self.text.width(l, 13.0, Weight::Regular);
        }
        let sb = (pb.0 - 6.0 - sw, 3.0, sw, 24.0);
        button_bg(cv, sb, Button::Quick);
        let mut x = sb.0 + 12.0;
        let level = self.wifi.as_ref().map(|(_, q)| status::wifi_level(*q)).unwrap_or(0);
        icons::wifi(cv, x + 9.0, 15.0, 17.0, level, icon, c("bar.icon_off"));
        x += 18.0 + 8.0;
        let (vol, muted) = self.volume.unwrap_or((0.0, true));
        icons::speaker(cv, x + 9.0, 15.0, 17.0, muted || vol <= 0.0, vol, icon);
        x += 18.0 + 10.0;
        if let (Some((cap, charging)), Some(label)) = (bat, &bat_label) {
            let (bx, by) = (x, 10.0);
            let frame = c("bar.battery");
            fill_rrect(cv, bx, by, 22.0, 11.0, 3.0, frame);
            // The hole shows the bar color, opaque.
            let hole = lite_ui::color::fade(bg, 1.0 / bg.alpha().max(0.01));
            fill_rrect(cv, bx + 1.5, by + 1.5, 19.0, 8.0, 2.0, hole);
            let level = if cap <= 15 && !charging { c("bar.battery_low") } else { fg };
            fill_rrect(cv, bx + 2.5, by + 2.5, 17.0 * cap.min(100) as f32 / 100.0, 6.0, 1.5, level);
            fill_rect(cv, bx + 22.5, by + 3.5, 2.0, 4.0, frame);
            self.text.draw(cv, label, (bx + 30.0).round(), 20.0, 13.0, Weight::Regular, dim);
        }
        self.buttons.push((sb, Button::Quick));

        let date = short_date(&now);
        let dw = self.text.width(&date, 13.0, Weight::Regular);
        self.text.draw(cv, &date, (sb.0 - 10.0 - dw).round(), 20.0, 13.0, Weight::Regular, dim);
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, _id: Id, ev: Pointer) {
        let at = |b: &Bar, x: f32, y: f32| b.buttons.iter().find(|(r, _)| inside(*r, x, y)).map(|(_, b)| *b);
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                self.hover = at(self, x, y);
                self.fx.hover(self.hover);
            }
            Pointer::Leave => {
                self.hover = None;
                self.fx.hover(None);
            }
            Pointer::Press { button: BTN_LEFT, x, y } => {
                if let Some(b) = at(self, x, y) {
                    // A panel's own button closes it; any other opens its app.
                    bus::send_or_start(b.app(), "toggle");
                }
                let _ = cx;
            }
            _ => {}
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        match msg.split_once(' ') {
            Some(("opened", app)) => self.open = Some(app.to_string()),
            Some(("closed", app)) if self.open.as_deref() == Some(app) => self.open = None,
            _ if msg == "status" => self.read_status(),
            _ => return,
        }
        cx.mark(0);
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let running = self.fx.running();
        self.fx_running = !running.is_empty();
        for b in running {
            if let Some(&(r, _)) = self.buttons.iter().find(|(_, x)| *x == b) {
                cx.mark_area(0, r);
            }
        }
        let m = Local::now().minute();
        if m != self.minute {
            // Once a minute: clock, Wi-Fi level, battery, and a volume set elsewhere.
            self.minute = m;
            self.read_status();
            cx.mark(0);
        }
    }

    fn animating(&self, _id: Id) -> bool {
        self.fx_running
    }

    fn wake_in(&self) -> Option<Duration> {
        let now = Local::now();
        let ms = (60 - now.second() as u64) * 1000 - now.timestamp_subsec_millis().min(999) as u64 + 20;
        Some(Duration::from_millis(ms))
    }
}

/// The bar's date, "sab 19 dic" or "Sat Dec 19": names and order from the catalog.
fn short_date(d: &DateTime<Local>) -> String {
    let wd = i18n::t("lite.bar.weekdays").split(',').nth(d.weekday().num_days_from_monday() as usize).unwrap_or("");
    let m = i18n::t("lite.bar.months").split(',').nth(d.month0() as usize).unwrap_or("");
    let day = d.day().to_string();
    i18n::tf("lite.bar.date", &[("weekday", wd), ("day", &day), ("month", m)])
}

fn main() {
    // The shell theme keys and built-in themes, before anything draws.
    lite_core::theme::init();
    i18n::load("lite-bar", include_str!("../i18n/en.json"));
    if app::command_line(bus::BAR, &["status"]) {
        app::run(bus::BAR, |cx: &mut Cx<Bar>| {
            cx.create(LayerSpec::bar(BAR_H));
            let mut bar = Bar {
                text: Text::new(),
                buttons: Vec::new(),
                hover: None,
                fx: Fades::default(),
                fx_running: false,
                open: None,
                wifi: None,
                battery: None,
                volume: None,
                minute: u32::MAX,
            };
            bar.read_status();
            bar
        });
    }
}
