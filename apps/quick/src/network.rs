//! The Network menu (LiteAura's `networkMenu.js`): the network in use as the figure,
//! its signal under it and the Wi-Fi switch beside it, the visible networks (a scan
//! button ends their heading), the saved ones and the wired links. A secured network not
//! yet saved asks for its passphrase; forgetting one asks first.
//!
//! Whatever manages Wi-Fi (NetworkManager, iwd, wpa_supplicant) is lite-sys's
//! business. A thread watches it while the menu is open and stops when it closes;
//! joins, scans and switches run on threads of their own.

use std::time::Duration;

use lite_sys::link;
use lite_sys::wifi::{self, Network, Saved, Status};
use lite_ui::dialog::{Confirm, DialogEvent, Form};
use lite_ui::hudmenu::{Figure, Line, Part, Small, Switch};
use lite_ui::keys::{code, Key};
use lite_ui::{i18n, inside, Canvas, Text};

use crate::menu::{self, figure, Menu, Out, Paint, Shared};

const SWITCH: u32 = 1;
const SCAN: u32 = 2;
/// A network that hides its name.
const HIDDEN: u32 = 3;
const NET: u32 = 100;
const DISCONNECT: u32 = 300;
const FORGET_ACTIVE: u32 = 301;
const SAVED: u32 = 400;
const FORGET: u32 = 500;
const WIRED: u32 = 600;
const SETTINGS: u32 = 4;

enum Dialog {
    Password(Box<Form>, Network),
    Forget(Confirm, Saved),
    /// The name and the password of a network that is in no list.
    Hidden(Box<Form>),
}

pub struct NetworkMenu {
    sh: Shared<Status>,
    dialog: Option<Dialog>,
}

const WIFI: [&str; 5] = ["hud/wifi-0", "hud/wifi-1", "hud/wifi-2", "hud/wifi-3", "hud/wifi-4"];
/// How good a signal is, by [`link::signal_level`].
const SIGNAL: [&str; 5] = ["lite.quick.signal.weak", "lite.quick.signal.weak", "lite.quick.signal.fair", "lite.quick.signal.good", "lite.quick.signal.excellent"];

/// The parts there are, on one line.
fn join<const N: usize>(bits: [Option<String>; N]) -> String {
    bits.into_iter().flatten().filter(|b| !b.is_empty()).collect::<Vec<_>>().join(" · ")
}

/// Why nothing answers for the network.
fn unavailable(s: &Status) -> String {
    if s.reason.is_empty() { i18n::t("net.nmUnavailable").into() } else { s.reason.clone() }
}

fn manager() -> Result<Box<dyn wifi::Manager>, String> {
    wifi::open().map_err(|s| unavailable(&s))
}

impl NetworkMenu {
    pub fn new() -> NetworkMenu {
        NetworkMenu { sh: Shared::default(), dialog: None }
    }

    fn connect(&mut self, net: Network, password: Option<String>) {
        let ok = i18n::tf("net.connectedTo", &[("ssid", &net.ssid)]);
        let fail = i18n::tf("net.connectFailedTo", &[("ssid", &net.ssid)]);
        self.sh.action("network", format!("connect:{}", net.ssid), ok, move || {
            let mut m = manager()?;
            m.connect(&net, password.as_deref()).map_err(|e| format!("{fail}: {e}"))?;
            Ok(Some(m.status()))
        });
    }

    fn visible_saved(s: &Status) -> Vec<Saved> {
        let active = s.connection.as_ref().map(|c| c.ssid.as_str());
        s.saved.iter().filter(|p| !p.ssid.is_empty() && Some(p.ssid.as_str()) != active).cloned().collect()
    }

    /// The figure: what the machine is connected with, and how.
    fn figure(s: &Status, busy: bool) -> Figure {
        let link = s.connection.as_ref().filter(|_| s.available);
        let wired = s.wired.iter().find(|i| i.up);
        let wifi_on = s.available && s.present && s.enabled;
        let connected = i18n::t("bt.connected").to_string();
        let value = match (link, wired) {
            (Some(c), _) => c.ssid.clone(),
            (None, Some(_)) => i18n::t("net.ethernet").into(),
            _ if wifi_on => i18n::t("net.notConnected").into(),
            _ => i18n::t("net.wifi").into(),
        };
        let sub = if let Some(c) = link {
            join([Some(connected), Some(i18n::t(SIGNAL[link::signal_level(c.strength).min(4) as usize]).into())])
        } else if let Some(w) = wired {
            join([Some(connected), Some(w.name.clone()), w.speed.map(|v| format!("{v} Mb/s"))])
        } else if !s.available {
            unavailable(s)
        } else if !s.present {
            i18n::t("net.noWifiHardware").into()
        } else if !s.hardware_enabled {
            i18n::t("net.hardwareSwitch").into()
        } else if s.enabled {
            s.interfaces.join(", ")
        } else {
            i18n::t("net.wifiOffHint").into()
        };
        let disabled = !s.available || !s.present || !s.hardware_enabled || busy;
        Figure { value, sub, off: link.is_none() && wired.is_none(), switch: Some(Switch { id: SWITCH, on: s.enabled, disabled }), ..Figure::default() }
    }

    /// The row of a visible network.
    fn line(s: &Status, i: usize, n: &Network, busy: bool, connecting: bool) -> Line {
        let title = if n.ssid.is_empty() { i18n::t("net.hiddenNetwork").to_string() } else { n.ssid.clone() };
        let icon = WIFI[n.level().min(4) as usize];
        let mut l = Line { id: NET + i as u32, icon, title, busy: connecting, ..Line::default() };
        if n.active {
            l.selected = true;
            // What it is: how it is protected, its band, this machine's address.
            let security = if n.security.is_empty() { i18n::t("net.open").to_string() } else { n.security.clone() };
            l.sub = join([Some(security), n.band.map(str::to_string), s.connection.as_ref().and_then(|c| c.ip4.clone())]);
            if s.saved.iter().any(|p| p.ssid == n.ssid) {
                l.buttons.push(("ui/trash", FORGET_ACTIVE));
            }
            l.buttons.push(("ui/close", DISCONNECT));
        } else {
            l.lock = n.secured;
            if n.known {
                l.value = i18n::t("net.known").into();
            }
            l.action = !busy;
        }
        l
    }
}

impl Menu for NetworkMenu {
    fn parts(&mut self) -> Vec<Part> {
        let Some(s) = self.sh.get() else {
            return vec![figure(i18n::t("net.wifi"), "", i18n::t("net.loading").into(), true)];
        };
        let busy = self.sh.any_busy();
        let mut v = vec![Part::Figure(Self::figure(&s, busy))];
        if s.available {
            // Switched off, or without an adapter, there is nothing to look for.
            if s.present && s.enabled {
                let scan = Small { id: SCAN, icon: "ui/refresh", busy: self.sh.is_busy("scan"), disabled: false };
                let hidden = Small { id: HIDDEN, icon: "ui/plus", busy: false, disabled: busy };
                v.push(Part::Heading(i18n::t("net.available").into(), vec![scan, hidden]));
                if s.networks.is_empty() {
                    v.push(Part::Note(i18n::t("net.noneFound").into()));
                }
            }
            for (i, n) in s.networks.iter().enumerate() {
                let connecting = self.sh.is_busy(&format!("connect:{}", n.ssid));
                v.push(Part::Row(Self::line(&s, i, n, busy, connecting)));
            }
            let saved = Self::visible_saved(&s);
            if !saved.is_empty() {
                v.push(Part::Heading(i18n::t("net.saved").into(), Vec::new()));
            }
            for (i, p) in saved.into_iter().enumerate() {
                let i = i as u32;
                let value = if p.autoconnect { String::new() } else { i18n::t("net.manual").to_string() };
                v.push(Part::Row(Line { id: SAVED + i, icon: "ui/lock", title: p.ssid, value, action: !busy, buttons: vec![("ui/trash", FORGET + i)], ..Line::default() }));
            }
            if !s.wired.is_empty() {
                v.push(Part::Heading(i18n::t("net.wired").into(), Vec::new()));
            }
            for (i, l) in s.wired.iter().enumerate() {
                let value = join([Some(i18n::t(if l.up { "net.up" } else { "net.down" }).to_string()), l.speed.map(|v| format!("{v} Mb/s"))]);
                v.push(Part::Row(Line { id: WIRED + i as u32, icon: "hud/ethernet", title: l.name.clone(), value, ..Line::default() }));
            }
        }
        v.push(Part::Link(SETTINGS, i18n::t("lite.quick.networkSettings").into()));
        v
    }

    fn paint_dialog(&mut self, cv: &mut Canvas, p: &mut Paint) {
        let win = (0.0, 0.0, p.win.0, p.win.1);
        match &mut self.dialog {
            Some(Dialog::Password(f, _) | Dialog::Hidden(f)) => {
                f.layout(p.text, p.win.0, p.win.1);
                f.paint(cv, p.text, win, |_| 0.0);
            }
            Some(Dialog::Forget(c, _)) => {
                c.layout(p.text, p.win.0, p.win.1);
                c.paint(cv, p.text, win, [0.0; 2]);
            }
            None => {}
        }
    }

    fn has_dialog(&self) -> bool {
        self.dialog.is_some()
    }

    fn press(&mut self, id: u32, _at: Option<f32>) -> Out {
        if id == SETTINGS {
            lite_core::bus::send_or_start("lite-settings", "open network");
            return Out::Close;
        }
        let Some(s) = self.sh.get() else { return Out::None };
        match id {
            SWITCH => {
                let on = !s.enabled;
                let ok = i18n::t(if on { "net.wifiOn" } else { "net.wifiOff" }).to_string();
                self.sh.action("network", "power".into(), ok, move || {
                    let mut m = manager()?;
                    m.set_enabled(on)?;
                    std::thread::sleep(Duration::from_millis(400));
                    Ok(Some(m.status()))
                });
                Out::Repaint
            }
            // Its row is there to look at while something else is being done.
            id if id >= WIRED => Out::None,
            id if self.sh.any_busy() && (NET..DISCONNECT).contains(&id) => Out::None,
            SCAN => {
                self.sh.action("network", "scan".into(), String::new(), || {
                    let mut m = manager()?;
                    m.scan()?;
                    // The manager scans on its own; look again once it had time.
                    std::thread::sleep(Duration::from_millis(2500));
                    Ok(Some(m.status()))
                });
                Out::Repaint
            }
            HIDDEN => {
                let title = i18n::t("net.hiddenNetwork");
                let f = Form::new(title, i18n::t("net.connect"), i18n::t("common.cancel"));
                self.dialog = Some(Dialog::Hidden(Box::new(f.text(i18n::t("net.wifi"), "", "").password(i18n::t("common.password"), ""))));
                Out::Repaint
            }
            DISCONNECT => {
                self.sh.action("network", "disconnect".into(), i18n::t("net.disconnected").into(), || {
                    let mut m = manager()?;
                    m.disconnect()?;
                    Ok(Some(m.status()))
                });
                Out::Repaint
            }
            FORGET_ACTIVE => {
                let ssid = s.connection.as_ref().map(|c| c.ssid.clone()).unwrap_or_default();
                if let Some(p) = s.saved.iter().find(|p| p.ssid == ssid) {
                    self.dialog = Some(Dialog::Forget(forget_dialog(p), p.clone()));
                }
                Out::Repaint
            }
            id if id >= FORGET => {
                if let Some(p) = Self::visible_saved(&s).get((id - FORGET) as usize) {
                    self.dialog = Some(Dialog::Forget(forget_dialog(p), p.clone()));
                }
                Out::Repaint
            }
            id if id >= SAVED => {
                if let Some(p) = Self::visible_saved(&s).get((id - SAVED) as usize) {
                    let net = s.networks.iter().find(|n| n.ssid == p.ssid).cloned().unwrap_or(Network { ssid: p.ssid.clone(), secured: true, known: true, ..Default::default() });
                    self.connect(net, None);
                }
                Out::Repaint
            }
            id if id >= NET => {
                let Some(n) = s.networks.get((id - NET) as usize).cloned() else { return Out::None };
                if n.enterprise {
                    return Out::Toast(i18n::t("net.enterprise").into(), false);
                }
                if n.secured && !n.known {
                    let title = i18n::tf("net.connectTo", &[("ssid", &n.ssid)]);
                    let f = Form::new(&title, i18n::t("net.connect"), i18n::t("common.cancel")).password(i18n::t("common.password"), "");
                    self.dialog = Some(Dialog::Password(Box::new(f), n));
                    return Out::Repaint;
                }
                self.connect(n, None);
                Out::Repaint
            }
            _ => Out::None,
        }
    }

    fn press_dialog(&mut self, text: &Text, x: f32, y: f32) -> Out {
        match self.dialog.take() {
            Some(Dialog::Password(mut f, n)) => match f.press(text, x, y) {
                DialogEvent::Submit => self.submit(f, n),
                DialogEvent::Cancel => Out::Repaint,
                _ => {
                    self.dialog = Some(Dialog::Password(f, n));
                    Out::Repaint
                }
            },
            Some(Dialog::Hidden(mut f)) => {
                let e = f.press(text, x, y);
                self.hidden_event(f, e)
            }
            Some(Dialog::Forget(c, p)) => {
                if inside(c.ok_r, x, y) {
                    let ok = i18n::tf("net.forgot", &[("ssid", &p.ssid)]);
                    self.sh.action("network", "forget".into(), ok, move || {
                        let mut m = manager()?;
                        m.forget(&p)?;
                        Ok(Some(m.status()))
                    });
                } else if !inside(c.cancel_r, x, y) {
                    self.dialog = Some(Dialog::Forget(c, p));
                }
                Out::Repaint
            }
            None => Out::None,
        }
    }

    fn key(&mut self, k: Key) -> Option<Out> {
        match self.dialog.take()? {
            Dialog::Password(mut f, n) => Some(match f.key(k) {
                DialogEvent::Submit => self.submit(f, n),
                DialogEvent::Cancel => Out::Repaint,
                _ => {
                    self.dialog = Some(Dialog::Password(f, n));
                    Out::Repaint
                }
            }),
            Dialog::Hidden(mut f) => {
                let e = f.key(k);
                Some(self.hidden_event(f, e))
            }
            Dialog::Forget(c, p) => {
                if k.code != code::ESC {
                    self.dialog = Some(Dialog::Forget(c, p));
                }
                Some(Out::Repaint)
            }
        }
    }

    fn open(&mut self) {
        let stop = self.sh.start();
        let snap = self.sh.snap.clone();
        std::thread::spawn(move || {
            let put = |s: Status| {
                if let Ok(mut g) = snap.lock() {
                    *g = Some(s);
                }
                menu::ping("network");
            };
            let mut m = match wifi::open() {
                Ok(m) => m,
                Err(s) => return put(*s),
            };
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                put(m.status());
                // Sleep until the manager reports a change; a burst of signals
                // (signal strengths) is read once.
                loop {
                    if stop.load(std::sync::atomic::Ordering::Relaxed) {
                        return;
                    }
                    if m.wait_change(Duration::from_secs(2)) {
                        let quiet = std::time::Instant::now() + Duration::from_millis(600);
                        while std::time::Instant::now() < quiet && m.wait_change(Duration::from_millis(200)) {}
                        break;
                    }
                }
            }
        });
    }

    fn close(&mut self) {
        self.sh.halt();
        self.dialog = None;
    }

    fn animating(&self) -> bool {
        self.sh.any_busy()
    }

    fn toasts(&mut self) -> Vec<(String, bool)> {
        self.sh.take_results()
    }
}

impl NetworkMenu {
    fn hidden_event(&mut self, f: Box<Form>, e: DialogEvent) -> Out {
        let ssid = f.value(0).trim().to_string();
        match e {
            DialogEvent::Submit if !ssid.is_empty() => {
                // No password: an open network.
                let pw = Some(f.value(1).to_string()).filter(|p| !p.is_empty());
                self.connect(Network { ssid, secured: pw.is_some(), hidden: true, ..Default::default() }, pw);
            }
            DialogEvent::Cancel => {}
            _ => self.dialog = Some(Dialog::Hidden(f)),
        }
        Out::Repaint
    }

    fn submit(&mut self, f: Box<Form>, n: Network) -> Out {
        let pw = f.value(0).to_string();
        if pw.is_empty() {
            let mut f = f;
            f.error = i18n::t("net.enterPassword").into();
            self.dialog = Some(Dialog::Password(f, n));
            return Out::Repaint;
        }
        self.connect(n, Some(pw));
        Out::Repaint
    }
}

fn forget_dialog(p: &Saved) -> Confirm {
    let msg = format!("{}\n{}", i18n::tf("net.forgetConfirmTitle", &[("name", &p.ssid)]), i18n::t("net.forgetConfirmBody"));
    Confirm::new(msg, i18n::t("common.forget"), i18n::t("common.cancel"), true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lite_sys::wifi::Connection;

    fn status() -> Status {
        let net = |ssid: &str, strength, secured, known, active| Network { ssid: ssid.into(), strength, secured, known, active, security: if secured { "WPA2".into() } else { String::new() }, ..Network::default() };
        Status {
            available: true,
            present: true,
            enabled: true,
            hardware_enabled: true,
            networks: vec![net("Home", 90, true, true, true), net("Library", 60, true, false, false), net("Guests", 40, false, true, false)],
            connection: Some(Connection { ssid: "Home".into(), strength: 90, security: "WPA2".into(), band: Some("5 GHz"), ip4: Some("192.0.2.7".into()) }),
            ..Status::default()
        }
    }

    #[test]
    fn the_network_in_use_is_the_figure() {
        i18n::load_str(include_str!("../i18n/en.json"), None);
        let mut s = status();
        let f = NetworkMenu::figure(&s, false);
        assert_eq!((f.value.as_str(), f.sub.as_str(), f.off), ("Home", "Connected · excellent signal", false));
        assert_eq!(f.switch, Some(Switch { id: SWITCH, on: true, disabled: false }));
        // Off, no adapter, nobody to ask: why, and a switch that cannot be pressed when
        // it would do nothing.
        s.connection = None;
        s.enabled = false;
        assert!(NetworkMenu::figure(&s, false).off);
        assert_eq!(NetworkMenu::figure(&s, false).sub, "Wi-Fi is off");
        assert!(!NetworkMenu::figure(&s, false).switch.unwrap().disabled);
        s.present = false;
        assert_eq!(NetworkMenu::figure(&s, false).sub, "No Wi-Fi hardware");
        assert!(NetworkMenu::figure(&s, false).switch.unwrap().disabled);
        let gone = Status { reason: "no manager runs".into(), ..Status::default() };
        assert_eq!(NetworkMenu::figure(&gone, false).sub, "no manager runs");
    }

    #[test]
    fn the_rows_say_what_can_be_done() {
        i18n::load_str(include_str!("../i18n/en.json"), None);
        let s = status();
        let home = NetworkMenu::line(&s, 0, &s.networks[0], false, false);
        assert!(home.selected && !home.action && home.buttons.len() == 1, "not saved: nothing to forget");
        assert_eq!(home.sub, "WPA2 · 192.0.2.7");
        let library = NetworkMenu::line(&s, 1, &s.networks[1], false, false);
        assert!(library.lock && library.action && library.value.is_empty());
        let guests = NetworkMenu::line(&s, 2, &s.networks[2], true, false);
        assert!(!guests.lock && !guests.action && guests.value == "Saved");
    }

    #[test]
    fn a_menu_with_no_manager_still_leads_to_the_settings() {
        let mut m = NetworkMenu::new();
        assert!(matches!(&m.parts()[..], [Part::Figure(_)]));
        *m.sh.snap.lock().unwrap() = Some(Status::default());
        assert!(matches!(&m.parts()[..], [Part::Figure(_), Part::Link(SETTINGS, _)]));
        // Switched off: no list, and no advice to look again.
        *m.sh.snap.lock().unwrap() = Some(Status { available: true, present: true, ..Status::default() });
        assert!(matches!(&m.parts()[..], [Part::Figure(_), Part::Link(SETTINGS, _)]));
    }
}
