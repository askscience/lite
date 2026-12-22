//! The Bluetooth menu (LiteAura's `bluetoothMenu.js`): the connected device's
//! battery (or its name) as the hero with the power switch, then Connected,
//! Paired and Nearby devices; a search button ends the Nearby label.
//!
//! BlueZ through lite-sys. A thread watches it while the menu is open; pairing,
//! connecting and searching run on threads of their own (a search keeps its
//! connection for 12 seconds: BlueZ stops discovering when its client leaves).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lite_sys::bt::{Ask, Asker, Bluez, Device, Status};
use lite_ui::dialog::{Confirm, DialogEvent, Prompt};
use lite_ui::hudmenu::{self, Hero, Row};
use lite_ui::keys::{code, Key};
use lite_ui::{i18n, inside, Canvas, Text, R};

use crate::menu::{self, Menu, Out, Paint, Shared};

const SWITCH: u32 = 1;
const SCAN: u32 = 2;
const ROW: u32 = 100;
const DISCONNECT: u32 = 300;
const FORGET: u32 = 500;

#[derive(Clone, Copy, PartialEq)]
enum Group {
    Connected,
    Paired,
    Nearby,
}

/// How long a device waits for the user.
const PATIENCE: Duration = Duration::from_secs(60);

/// What a device being paired asks, between its thread and the menu.
#[derive(Default)]
struct Talk {
    /// The device's name and its question, until answered.
    ask: Option<(String, Ask)>,
    answer: Option<Option<String>>,
}

/// The question as a dialog.
enum Question {
    /// A number: the same on both, or to be typed there.
    Number(Confirm),
    Code(Prompt),
}

/// The pairing thread's side: asks through the menu and waits.
fn asker(talk: Arc<Mutex<Talk>>, name: String) -> Asker {
    Box::new(move |a| {
        let wait = matches!(a, Ask::Confirm(_) | Ask::Pin | Ask::Passkey);
        {
            let mut t = talk.lock().ok()?;
            t.answer = None;
            t.ask = (a != Ask::Done).then(|| (name.clone(), a));
        }
        menu::ping("bluetooth");
        let until = Instant::now() + PATIENCE;
        while wait && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(100));
            let mut t = talk.lock().ok()?;
            if let Some(r) = t.answer.take() {
                return r;
            }
            // The menu closed.
            t.ask.as_ref()?;
        }
        if wait {
            talk.lock().ok()?.ask = None;
            menu::ping("bluetooth");
        }
        None
    })
}

pub struct BluetoothMenu {
    talk: Arc<Mutex<Talk>>,
    question: Option<Question>,
    sh: Shared<Status>,
    zones: Vec<(R, u32)>,
    /// The devices of the rows as painted, by row index.
    rows: Vec<Device>,
    dialog: Option<(Confirm, Device)>,
}

fn open_bluez() -> Result<Bluez, String> {
    Bluez::open().map_err(|s| if s.reason.is_empty() { i18n::t("bt.noHardware").to_string() } else { s.reason })
}

fn groups(s: &Status) -> [(Group, Vec<Device>); 3] {
    let d = &s.devices;
    [
        (Group::Connected, d.iter().filter(|x| x.connected).cloned().collect()),
        (Group::Paired, d.iter().filter(|x| x.paired && !x.connected).cloned().collect()),
        (Group::Nearby, d.iter().filter(|x| !x.paired && !x.connected && !x.blocked).cloned().collect()),
    ]
}

impl BluetoothMenu {
    pub fn new() -> BluetoothMenu {
        BluetoothMenu { sh: Shared::default(), zones: Vec::new(), rows: Vec::new(), dialog: None, talk: Arc::default(), question: None }
    }

    fn run(&self, what: &'static str, d: &Device, ok: String, fail: String) {
        let id = d.id.clone();
        let (talk, name) = (self.talk.clone(), d.name.clone());
        self.sh.action("bluetooth", d.id.clone(), ok, move || {
            let mut b = open_bluez()?;
            let r = match what {
                "pair" => {
                    let r = b.pair(&id, asker(talk.clone(), name));
                    if let Ok(mut t) = talk.lock() {
                        t.ask = None;
                    }
                    r
                }
                "connect" => b.connect(&id),
                "disconnect" => b.disconnect(&id),
                _ => b.forget(&id),
            };
            r.map_err(|e| format!("{fail}: {e}"))?;
            Ok(Some(b.status()))
        });
    }
}

impl BluetoothMenu {
    /// Brings the dialog to what the device asks now.
    fn listen(&mut self) {
        let Ok(t) = self.talk.lock() else { return };
        self.question = t.ask.as_ref().and_then(|(name, a)| {
            let say = |key: &str, code: &str| i18n::tf(key, &[("name", name), ("code", code)]);
            let (ok, no) = (i18n::t("common.ok"), i18n::t("common.cancel"));
            match a {
                Ask::Confirm(n) => Some(Question::Number(Confirm::new(say("lite.quick.bt.confirm", n), ok, no, false))),
                Ask::Show(n) => Some(Question::Number(Confirm::new(say("lite.quick.bt.show", n), ok, no, false))),
                Ask::Pin | Ask::Passkey => Some(Question::Code(Prompt::new(say("lite.quick.bt.pin", ""), "", ok, no))),
                Ask::Done => None,
            }
        });
    }

    fn reply(&mut self, r: Option<String>) -> Out {
        if let Ok(mut t) = self.talk.lock() {
            t.ask = None;
            t.answer = Some(r);
        }
        self.question = None;
        Out::Repaint
    }
}

impl Menu for BluetoothMenu {
    fn height(&mut self, _text: &Text, max: f32) -> f32 {
        let mut h = hudmenu::PAD * 2.0 + hudmenu::HERO_H;
        match self.sh.get() {
            Some(s) if s.available && s.present && s.powered => {
                for (_, list) in groups(&s) {
                    h += hudmenu::GAP + hudmenu::LABEL_H + if list.is_empty() { hudmenu::NOTE_H } else { list.len() as f32 * hudmenu::ROW_SUB_H };
                }
            }
            Some(s) if !s.available => h += hudmenu::NOTE_H * 2.0,
            _ => h += hudmenu::NOTE_H,
        }
        h.min(max)
    }

    fn paint(&mut self, cv: &mut Canvas, p: &mut Paint, r: R) {
        self.zones.clear();
        self.rows.clear();
        hudmenu::popup(cv, r, lite_core::theme::c("panel.card"));
        let (x, w) = (r.0 + hudmenu::PAD, r.2 - 2.0 * hudmenu::PAD);
        let mut y = r.1 + hudmenu::PAD;
        let bottom = r.1 + r.3 - hudmenu::PAD;
        let s = self.sh.get();
        let busy = self.sh.any_busy();
        let on = s.as_ref().is_some_and(|s| s.available && s.present && s.powered);
        let linked: Vec<Device> = if on { s.as_ref().map(|s| s.devices.iter().filter(|d| d.connected).cloned().collect()).unwrap_or_default() } else { Vec::new() };
        let with_battery = linked.iter().find(|d| d.battery.is_some());
        let (value, is_text) = match (with_battery, linked.len()) {
            (Some(d), _) => (format!("{}%", d.battery.unwrap_or(0)), false),
            (None, 1) => (linked[0].name.clone(), true),
            (None, n) if n > 1 => (i18n::tf("bt.connectedCount", &[("count", &n.to_string())]), true),
            _ => (i18n::t("bluetooth.label").to_string(), true),
        };
        let hint = match &s {
            None => i18n::t("bt.reading").to_string(),
            Some(s) if !s.available => if s.reason.is_empty() { i18n::t("bt.bluezUnavailable").to_string() } else { s.reason.clone() },
            Some(s) if !s.present => i18n::t("bt.noHardware").to_string(),
            Some(s) if !s.powered => i18n::t("bluetooth.off").to_string(),
            Some(s) if s.discovering => i18n::t("bt.searching").to_string(),
            Some(s) if with_battery.is_some() || linked.len() > 1 => {
                linked.iter().map(|d| d.name.clone()).chain(std::iter::once(s.adapter.clone())).filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ")
            }
            Some(s) if !s.adapter.is_empty() => s.adapter.clone(),
            Some(_) => i18n::t("bt.ready").to_string(),
        };
        let can_switch = s.as_ref().is_some_and(|s| s.available && s.present) && !busy;
        let sw = hudmenu::hero(
            cv,
            p.text,
            x,
            y,
            w,
            &Hero {
                value: &value,
                is_text,
                off: linked.is_empty(),
                icon: if on { "hud/bluetooth" } else { "hud/bluetooth-off" },
                icon_on: !linked.is_empty(),
                warn: false,
                hint: &hint,
                switch: Some(if s.as_ref().is_some_and(|s| s.powered) { 1.0 } else { 0.0 }),
                switch_disabled: !can_switch,
            },
        );
        if let (Some(sw), true) = (sw, can_switch) {
            self.zones.push((sw, SWITCH));
        }
        y += hudmenu::HERO_H;
        let Some(s) = s else {
            hudmenu::note(cv, p.text, x, y, w, i18n::t("bt.loading"));
            return;
        };
        if !s.available {
            hudmenu::note(cv, p.text, x, y, w, i18n::t("bt.unavailable"));
            hudmenu::note(cv, p.text, x, y + hudmenu::NOTE_H, w, if s.reason.is_empty() { i18n::t("bt.bluezUnreachable") } else { &s.reason });
            return;
        }
        if !s.present {
            hudmenu::note(cv, p.text, x, y, w, i18n::t("bt.noHardware"));
            return;
        }
        if !s.powered {
            hudmenu::note(cv, p.text, x, y, w, i18n::t("bt.turnOnBody"));
            return;
        }
        let scanning = self.sh.is_busy("scan") || s.discovering;
        for (group, list) in groups(&s) {
            if y + hudmenu::GAP + hudmenu::LABEL_H > bottom {
                break;
            }
            y += hudmenu::GAP;
            let title = i18n::t(match group {
                Group::Connected => "bt.connected",
                Group::Paired => "bt.paired",
                Group::Nearby => "bt.nearby",
            });
            let count = (!list.is_empty()).then(|| list.len().to_string());
            let right = hudmenu::label(cv, p.text, x, y, w, title, count.as_deref());
            if group == Group::Nearby {
                let sb = hudmenu::label_button(right, y);
                if scanning {
                    lite_ui::feedback::spinner(cv, sb.0 + sb.2 / 2.0, sb.1 + sb.3 / 2.0, 14.0, p.spin, lite_core::theme::c("palette.muted"));
                } else {
                    hudmenu::icon_button(cv, sb, "ui/refresh", (p.hover)(SCAN), false);
                    self.zones.push((sb, SCAN));
                }
            }
            y += hudmenu::LABEL_H;
            if list.is_empty() {
                let note = match group {
                    Group::Nearby if scanning => "bt.searching",
                    Group::Connected => "bt.noneConnected",
                    Group::Paired => "bt.nonePaired",
                    Group::Nearby => "bt.noneFound",
                };
                hudmenu::note(cv, p.text, x, y, w, i18n::t(note));
                y += hudmenu::NOTE_H;
                continue;
            }
            for d in list {
                if y + hudmenu::ROW_SUB_H > bottom {
                    break;
                }
                let i = self.rows.len() as u32;
                let rr = (x, y, w, hudmenu::ROW_SUB_H);
                let sub = [d.connected.then(|| i18n::t("bt.connected").to_string()), Some(d.address.clone()), d.rssi.map(|v| format!("{v} dBm"))]
                    .into_iter()
                    .flatten()
                    .filter(|b| !b.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ");
                let battery = d.battery.map(|b| format!("{b}%"));
                let in_flight = self.sh.is_busy(&d.id);
                let (buttons, button_id): (&[&str], u32) = match group {
                    _ if in_flight => (&[], 0),
                    Group::Connected => (&["ui/close"], DISCONNECT + i),
                    Group::Paired => (&["ui/trash"], FORGET + i),
                    Group::Nearby => (&[], 0),
                };
                let hov = [(p.hover)(button_id)];
                let clickable = !in_flight && group != Group::Connected && !busy;
                let rects = hudmenu::row(
                    cv,
                    p.text,
                    rr,
                    &Row {
                        icon: d.icon(),
                        title: &d.name,
                        sub: Some(&sub),
                        value: battery.as_deref(),
                        selected: group == Group::Connected,
                        action: clickable,
                        hover: (p.hover)(ROW + i),
                        busy: in_flight.then_some(p.spin),
                        buttons,
                        button_hover: &hov,
                        ..Default::default()
                    },
                );
                if clickable {
                    self.zones.push((rr, ROW + i));
                }
                if let Some(b) = rects.first() {
                    self.zones.push((*b, button_id));
                }
                self.rows.push(d);
                y += hudmenu::ROW_SUB_H;
            }
        }
    }

    fn paint_dialog(&mut self, cv: &mut Canvas, p: &mut Paint) {
        let window = (0.0, 0.0, p.win.0, p.win.1);
        match &mut self.question {
            Some(Question::Number(c)) => {
                c.layout(p.text, p.win.0, p.win.1);
                return c.paint(cv, p.text, window, [0.0, 0.0]);
            }
            Some(Question::Code(c)) => {
                c.layout(p.text, p.win.0, p.win.1);
                return c.paint(cv, p.text, window, [0.0, 0.0]);
            }
            None => {}
        }
        if let Some((c, _)) = &mut self.dialog {
            c.layout(p.text, p.win.0, p.win.1);
            c.paint(cv, p.text, (0.0, 0.0, p.win.0, p.win.1), [0.0, 0.0]);
        }
    }

    fn has_dialog(&self) -> bool {
        self.dialog.is_some() || self.question.is_some()
    }

    fn zones(&self) -> &[(R, u32)] {
        &self.zones
    }

    fn press(&mut self, id: u32, _x: f32, _y: f32) -> Out {
        let Some(s) = self.sh.get() else { return Out::None };
        match id {
            SWITCH => {
                let on = !s.powered;
                let ok = i18n::t(if on { "bt.on" } else { "bluetooth.off" }).to_string();
                let fail = i18n::t("bt.powerFailed").to_string();
                self.sh.action("bluetooth", "power".into(), ok, move || {
                    let mut b = open_bluez()?;
                    b.set_powered(on).map_err(|e| format!("{fail}: {e}"))?;
                    std::thread::sleep(Duration::from_millis(300));
                    Ok(Some(b.status()))
                });
            }
            SCAN => {
                let fail = i18n::t("bt.scanFailed").to_string();
                self.sh.action("bluetooth", "scan".into(), String::new(), move || {
                    let mut b = open_bluez()?;
                    b.start_discovery().map_err(|e| format!("{fail}: {e}"))?;
                    std::thread::sleep(Duration::from_secs(12));
                    b.stop_discovery();
                    Ok(Some(b.status()))
                });
            }
            id if id >= FORGET => {
                if let Some(d) = self.rows.get((id - FORGET) as usize).cloned() {
                    let msg = format!("{}\n{}", i18n::tf("bt.forgetConfirmTitle", &[("name", &d.name)]), i18n::t("bt.forgetConfirmBody"));
                    self.dialog = Some((Confirm::new(msg, i18n::t("common.forget"), i18n::t("common.cancel"), true), d));
                }
            }
            id if id >= DISCONNECT => {
                if let Some(d) = self.rows.get((id - DISCONNECT) as usize).cloned() {
                    self.run("disconnect", &d, i18n::tf("bt.disconnectedFrom", &[("name", &d.name)]), i18n::tf("bt.disconnectFailed", &[("name", &d.name)]));
                }
            }
            id if id >= ROW => {
                if let Some(d) = self.rows.get((id - ROW) as usize).cloned() {
                    let ok = i18n::tf("bt.connectedTo", &[("name", &d.name)]);
                    if d.paired {
                        self.run("connect", &d, ok, i18n::tf("bt.connectFailed", &[("name", &d.name)]));
                    } else {
                        self.run("pair", &d, ok, i18n::tf("bt.pairFailed", &[("name", &d.name)]));
                    }
                }
            }
            _ => return Out::None,
        }
        Out::Repaint
    }

    fn press_dialog(&mut self, text: &Text, x: f32, y: f32) -> Out {
        match &mut self.question {
            Some(Question::Number(c)) if inside(c.ok_r, x, y) => return self.reply(Some(String::new())),
            Some(Question::Number(c)) if inside(c.cancel_r, x, y) => return self.reply(None),
            Some(Question::Number(_)) => return Out::None,
            Some(Question::Code(p)) => {
                return match p.press(text, x, y) {
                    DialogEvent::Submit => {
                        let v = p.value().trim().to_string();
                        self.reply(Some(v))
                    }
                    DialogEvent::Cancel => self.reply(None),
                    _ => Out::Repaint,
                }
            }
            None => {}
        }
        if let Some((c, d)) = self.dialog.take() {
            if inside(c.ok_r, x, y) {
                self.run("forget", &d, i18n::tf("bt.forgot", &[("name", &d.name)]), i18n::tf("bt.forgetFailed", &[("name", &d.name)]));
            } else if !inside(c.cancel_r, x, y) {
                self.dialog = Some((c, d));
            }
        }
        Out::Repaint
    }

    fn key(&mut self, k: Key) -> Option<Out> {
        match &mut self.question {
            Some(Question::Number(_)) => {
                return Some(match k.code {
                    code::ENTER => self.reply(Some(String::new())),
                    code::ESC => self.reply(None),
                    _ => Out::None,
                })
            }
            Some(Question::Code(p)) => {
                return Some(match p.key(k) {
                    DialogEvent::Submit => {
                        let v = p.value().trim().to_string();
                        self.reply(Some(v))
                    }
                    DialogEvent::Cancel => self.reply(None),
                    _ => Out::Repaint,
                })
            }
            None => {}
        }
        let d = self.dialog.take()?;
        if k.code != code::ESC {
            self.dialog = Some(d);
        }
        Some(Out::Repaint)
    }

    fn open(&mut self) {
        let stop = self.sh.start();
        let snap = self.sh.snap.clone();
        std::thread::spawn(move || {
            let put = |s: Status| {
                if let Ok(mut g) = snap.lock() {
                    *g = Some(s);
                }
                menu::ping("bluetooth");
            };
            let mut b = match Bluez::open() {
                Ok(b) => b,
                Err(s) => return put(s),
            };
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                put(b.status());
                loop {
                    if stop.load(std::sync::atomic::Ordering::Relaxed) {
                        return;
                    }
                    if b.wait_change(Duration::from_secs(2)) {
                        let quiet = std::time::Instant::now() + Duration::from_millis(500);
                        while std::time::Instant::now() < quiet && b.wait_change(Duration::from_millis(150)) {}
                        break;
                    }
                }
            }
        });
    }

    fn close(&mut self) {
        self.sh.halt();
        self.dialog = None;
        // A device still asking is refused.
        self.reply(None);
    }

    fn refresh(&mut self) -> bool {
        self.listen();
        true
    }

    fn animating(&self) -> bool {
        self.sh.any_busy()
    }

    fn toasts(&mut self) -> Vec<(String, bool)> {
        self.sh.take_results()
    }
}
