//! The Bluetooth menu (LiteAura's `bluetoothMenu.js`): the connected device as the
//! figure, its battery under it and the power switch beside it, then the devices the
//! machine knows and the nearby ones; a search button ends their heading.
//!
//! BlueZ through lite-sys. A thread watches it while the menu is open; pairing,
//! connecting and searching run on threads of their own (a search keeps its
//! connection for 12 seconds: BlueZ stops discovering when its client leaves).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lite_sys::bt::{Ask, Asker, Bluez, Device, Status};
use lite_ui::dialog::{Confirm, DialogEvent, Prompt};
use lite_ui::hudmenu::{Figure, Line, Part, Small, Switch};
use lite_ui::keys::{code, Key};
use lite_ui::{i18n, inside, Canvas, Text};

use crate::menu::{self, figure, Menu, Out, Paint, Shared};

const SWITCH: u32 = 1;
const SCAN: u32 = 2;
const ROW: u32 = 100;
const DISCONNECT: u32 = 300;
const FORGET: u32 = 500;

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
    /// The devices of the rows, by row index.
    rows: Vec<Device>,
    dialog: Option<(Confirm, Device)>,
}

/// Why BlueZ does not answer.
fn unavailable(s: &Status) -> String {
    if s.reason.is_empty() { i18n::t("bt.bluezUnavailable").to_string() } else { s.reason.clone() }
}

fn open_bluez() -> Result<Bluez, String> {
    Bluez::open().map_err(|s| if s.available { i18n::t("bt.noHardware").to_string() } else { unavailable(&s) })
}

/// The devices the machine knows, the connected ones first, and the others nearby.
fn groups(s: &Status) -> (Vec<Device>, Vec<Device>) {
    let d = &s.devices;
    let connected = d.iter().filter(|x| x.connected);
    let known = connected.chain(d.iter().filter(|x| x.paired && !x.connected)).cloned().collect();
    (known, d.iter().filter(|x| !x.paired && !x.connected && !x.blocked).cloned().collect())
}

/// The heading of the devices that are not known yet, with the search.
fn nearby(scanning: bool) -> Part {
    Part::Heading(i18n::t("bt.nearby").into(), vec![Small { id: SCAN, icon: "ui/refresh", busy: scanning, disabled: false }])
}

/// The figure: the device in use, and its battery.
fn device(s: &Status, busy: bool) -> Figure {
    let on = s.available && s.present && s.powered;
    let linked: Vec<&Device> = s.devices.iter().filter(|d| on && d.connected).collect();
    let battery = |d: &Device| d.battery.map(|b| i18n::tf("lite.quick.bt.battery", &[("percent", &format!("{b}%"))]));
    let value = match linked[..] {
        [] => i18n::t("bluetooth.label").to_string(),
        [one] => one.name.clone(),
        _ => i18n::tf("bt.connectedCount", &[("count", &linked.len().to_string())]),
    };
    let sub = if !s.available {
        unavailable(s)
    } else if !s.present {
        i18n::t("bt.noHardware").to_string()
    } else if !s.powered {
        i18n::t("bt.turnOnBody").to_string()
    } else if let [one] = linked[..] {
        [Some(i18n::t("bt.connected").to_string()), battery(one)].into_iter().flatten().collect::<Vec<_>>().join(" · ")
    } else if !linked.is_empty() {
        linked.iter().map(|d| d.name.as_str()).collect::<Vec<_>>().join(" · ")
    } else if s.discovering {
        i18n::t("bt.searching").to_string()
    } else if !s.adapter.is_empty() {
        s.adapter.clone()
    } else {
        i18n::t("bt.ready").to_string()
    };
    Figure { value, sub, off: linked.is_empty(), switch: Some(Switch { id: SWITCH, on: s.powered, disabled: !s.available || !s.present || busy }), ..Figure::default() }
}

impl BluetoothMenu {
    pub fn new() -> BluetoothMenu {
        BluetoothMenu { sh: Shared::default(), rows: Vec::new(), dialog: None, talk: Arc::default(), question: None }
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

/// The glyph of a device's row.
fn icon(d: &Device) -> &'static str {
    match d.kind.as_str() {
        "keyboard" => "ui/keyboard",
        "mouse" => "ui/mouse",
        "tablet" => "ui/touchpad",
        "printer" => "ui/printer",
        _ => d.icon(),
    }
}

impl Menu for BluetoothMenu {
    fn parts(&mut self) -> Vec<Part> {
        self.rows.clear();
        let Some(s) = self.sh.get() else {
            return vec![figure(i18n::t("bluetooth.label"), "", i18n::t("bt.loading").into(), true)];
        };
        let busy = self.sh.any_busy();
        let mut v = vec![Part::Figure(device(&s, busy))];
        if !s.available || !s.present || !s.powered {
            return v;
        }
        let scanning = self.sh.is_busy("scan") || s.discovering;
        let (known, near) = groups(&s);
        v.push(Part::Heading(i18n::t("plugin.scanprint.section.devices").into(), Vec::new()));
        if known.is_empty() {
            v.push(Part::Note(i18n::t("bt.nonePaired").into()));
        }
        let first_near = known.len();
        for (i, d) in known.into_iter().chain(near).enumerate() {
            if i == first_near {
                v.push(nearby(scanning));
            }
            let id = i as u32;
            let in_flight = self.sh.is_busy(&d.id);
            let buttons = match (i < first_near, d.connected) {
                _ if in_flight => Vec::new(),
                (true, true) => vec![("ui/close", DISCONNECT + id)],
                (true, false) => vec![("ui/trash", FORGET + id)],
                _ => Vec::new(),
            };
            v.push(Part::Row(Line {
                id: ROW + id,
                icon: icon(&d),
                title: d.name.clone(),
                value: d.battery.map(|b| format!("{b}%")).unwrap_or_default(),
                selected: d.connected,
                action: !in_flight && !d.connected && !busy,
                busy: in_flight,
                buttons,
                ..Line::default()
            }));
            self.rows.push(d);
        }
        if self.rows.len() == first_near {
            v.push(nearby(scanning));
            v.push(Part::Note(i18n::t(if scanning { "bt.searching" } else { "bt.noneFound" }).into()));
        }
        v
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

    fn press(&mut self, id: u32, _at: Option<f32>) -> Out {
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
            // A row that only tells something, or while something else is being done.
            id if self.sh.any_busy() || self.rows.get((id - ROW) as usize).is_none_or(|d| d.connected) => return Out::None,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(name: &str, connected: bool, paired: bool) -> Device {
        Device { id: name.into(), name: name.into(), connected, paired, ..Device::default() }
    }

    #[test]
    fn the_device_in_use_is_the_figure() {
        i18n::load_str(include_str!("../i18n/en.json"), None);
        let mut s = Status { available: true, present: true, powered: true, devices: vec![dev("Keyboard", false, true), dev("Headphones", true, true)], ..Status::default() };
        s.devices[1].battery = Some(80);
        let f = device(&s, false);
        assert_eq!((f.value.as_str(), f.sub.as_str(), f.off), ("Headphones", "Connected · battery 80%", false));
        s.devices[0].connected = true;
        assert_eq!((device(&s, false).value.as_str(), device(&s, false).sub.as_str()), ("2 connected", "Keyboard · Headphones"));
        s.powered = false;
        let f = device(&s, false);
        assert!(f.off && f.value == "Bluetooth" && !f.switch.unwrap().disabled);
        s.present = false;
        assert!(device(&s, false).switch.unwrap().disabled);
    }

    #[test]
    fn the_rows_are_the_known_devices_then_the_nearby_ones() {
        let mut m = BluetoothMenu::new();
        let mut blocked = dev("Blocked", false, false);
        blocked.blocked = true;
        let devices = vec![dev("New", false, false), dev("Keyboard", false, true), dev("Headphones", true, true), blocked];
        *m.sh.snap.lock().unwrap() = Some(Status { available: true, present: true, powered: true, devices, ..Status::default() });
        let v = m.parts();
        assert_eq!(m.rows.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["Headphones", "Keyboard", "New"]);
        let rows: Vec<&Line> = v.iter().filter_map(|p| if let Part::Row(l) = p { Some(l) } else { None }).collect();
        assert!(rows[0].selected && rows[0].buttons == [("ui/close", DISCONNECT)]);
        assert!(rows[1].action && rows[1].buttons == [("ui/trash", FORGET + 1)]);
        assert!(rows[2].action && rows[2].buttons.is_empty());
        // The connected one does nothing when its row is pressed.
        assert!(matches!(m.press(ROW, None), Out::None));
    }
}
