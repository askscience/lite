//! The Network menu (LiteAura's `networkMenu.js`): the signal of the network in
//! use as the hero with the Wi-Fi switch, the visible networks (a scan button
//! ends their label), the saved ones and the wired links. A secured network not
//! yet saved asks for its passphrase; forgetting one asks first.
//!
//! Whatever manages Wi-Fi (NetworkManager, iwd, wpa_supplicant) is lite-sys's
//! business. A thread watches it while the menu is open and stops when it closes;
//! joins, scans and switches run on threads of their own.

use std::time::Duration;

use lite_sys::wifi::{self, Network, Saved, Status};
use lite_ui::dialog::{Confirm, DialogEvent, Form};
use lite_ui::hudmenu::{self, Hero, Row};
use lite_ui::keys::{code, Key};
use lite_ui::{i18n, inside, Canvas, Text, R};

use crate::menu::{self, Menu, Out, Paint, Shared};

const SWITCH: u32 = 1;
const SCAN: u32 = 2;
/// A network that hides its name.
const HIDDEN: u32 = 3;
const NET: u32 = 100;
const DISCONNECT: u32 = 300;
const FORGET_ACTIVE: u32 = 301;
const SAVED: u32 = 400;
const FORGET: u32 = 500;

enum Dialog {
    Password(Box<Form>, Network),
    Forget(Confirm, Saved),
    /// The name and the password of a network that is in no list.
    Hidden(Box<Form>),
}

pub struct NetworkMenu {
    sh: Shared<Status>,
    zones: Vec<(R, u32)>,
    dialog: Option<Dialog>,
}

fn manager() -> Result<Box<dyn wifi::Manager>, String> {
    wifi::open().map_err(|s| s.reason)
}

impl NetworkMenu {
    pub fn new() -> NetworkMenu {
        NetworkMenu { sh: Shared::default(), zones: Vec::new(), dialog: None }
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

    fn sub_of(n: &Network) -> String {
        let mut bits: Vec<String> = Vec::new();
        if n.known && !n.active {
            bits.push(i18n::t("net.known").into());
        }
        bits.push(if n.security.is_empty() { i18n::t("net.open").into() } else { n.security.clone() });
        if let Some(b) = n.band {
            bits.push(b.into());
        }
        bits.join(" · ")
    }
}

impl Menu for NetworkMenu {
    fn height(&mut self, _text: &Text, max: f32) -> f32 {
        let mut h = hudmenu::PAD * 2.0 + hudmenu::HERO_H;
        match self.sh.get() {
            None => h += hudmenu::NOTE_H,
            Some(s) if !s.available => h += hudmenu::NOTE_H * 2.0,
            Some(s) => {
                h += hudmenu::LABEL_H + s.networks.len().max(1) as f32 * hudmenu::ROW_SUB_H;
                let saved = Self::visible_saved(&s).len();
                if saved > 0 {
                    h += hudmenu::GAP + hudmenu::LABEL_H + saved as f32 * hudmenu::ROW_SUB_H;
                }
                if !s.wired.is_empty() {
                    h += hudmenu::GAP + hudmenu::LABEL_H + s.wired.len() as f32 * hudmenu::ROW_SUB_H;
                }
            }
        }
        h.min(max)
    }

    fn paint(&mut self, cv: &mut Canvas, p: &mut Paint, r: R) {
        self.zones.clear();
        hudmenu::popup(cv, r, lite_core::theme::c("panel.card"));
        let (x, w) = (r.0 + hudmenu::PAD, r.2 - 2.0 * hudmenu::PAD);
        let mut y = r.1 + hudmenu::PAD;
        let bottom = r.1 + r.3 - hudmenu::PAD;
        let Some(s) = self.sh.get() else {
            hudmenu::hero(cv, p.text, x, y, w, &Hero { value: i18n::t("net.wifi"), is_text: true, off: true, icon: "hud/wifi-off", icon_on: false, warn: false, hint: "", switch: None, switch_disabled: true });
            hudmenu::note(cv, p.text, x, y + hudmenu::HERO_H, w, i18n::t("net.loading"));
            return;
        };
        let busy = self.sh.any_busy();
        let link = if s.available { s.connection.clone() } else { None };
        let wired_up = s.wired.iter().find(|i| i.up).cloned();
        let wifi_on = s.available && s.present && s.enabled;
        let (value, is_text) = match (&link, &wired_up) {
            (Some(c), _) => (format!("{}%", c.strength), false),
            (None, Some(_)) => (i18n::t("net.ethernet").to_string(), true),
            _ if wifi_on => (i18n::t("net.notConnected").to_string(), true),
            _ => (i18n::t("net.wifi").to_string(), true),
        };
        let icon = match (&link, &wired_up) {
            (Some(c), _) => ["hud/wifi-0", "hud/wifi-1", "hud/wifi-2", "hud/wifi-3", "hud/wifi-4"][lite_sys::link::signal_level(c.strength) as usize],
            (None, Some(_)) => "hud/ethernet",
            _ if wifi_on => "hud/wifi-0",
            _ if !s.hardware_enabled => "hud/wifi-blocked",
            _ => "hud/wifi-off",
        };
        let hint = if !s.available {
            if s.reason.is_empty() { i18n::t("net.nmUnavailable").to_string() } else { s.reason.clone() }
        } else if let Some(c) = &link {
            [Some(c.ssid.clone()), Some(c.security.clone()), c.band.map(str::to_string), c.ip4.clone()].into_iter().flatten().filter(|b| !b.is_empty()).collect::<Vec<_>>().join(" · ")
        } else if let Some(wd) = &wired_up {
            [Some(wd.name.clone()), wd.speed.map(|v| format!("{v} Mb/s"))].into_iter().flatten().collect::<Vec<_>>().join(" · ")
        } else if !s.present {
            i18n::t("net.noWifiHardware").to_string()
        } else if !s.hardware_enabled {
            i18n::t("net.hardwareSwitch").to_string()
        } else if s.enabled {
            s.interfaces.join(", ")
        } else {
            i18n::t("net.wifiOffHint").to_string()
        };
        let switch_disabled = !s.available || !s.present || !s.hardware_enabled || busy;
        let sw = hudmenu::hero(
            cv,
            p.text,
            x,
            y,
            w,
            &Hero { value: &value, is_text, off: link.is_none() && wired_up.is_none(), icon, icon_on: link.is_some() || wired_up.is_some(), warn: false, hint: &hint, switch: Some(if s.enabled { 1.0 } else { 0.0 }), switch_disabled },
        );
        if let (Some(sw), false) = (sw, switch_disabled) {
            self.zones.push((sw, SWITCH));
        }
        y += hudmenu::HERO_H;
        if !s.available {
            hudmenu::note(cv, p.text, x, y, w, i18n::t("net.unavailable"));
            hudmenu::note(cv, p.text, x, y + hudmenu::NOTE_H, w, if s.reason.is_empty() { i18n::t("net.nmUnreachable") } else { &s.reason });
            return;
        }

        // Visible networks; the scan button ends the label.
        let count = (!s.networks.is_empty()).then(|| s.networks.len().to_string());
        let right = hudmenu::label(cv, p.text, x, y, w, i18n::t("net.available"), count.as_deref());
        let scanning = self.sh.is_busy("scan");
        let sb = hudmenu::label_button(right, y);
        let can_scan = s.present && s.enabled && !scanning;
        if scanning {
            lite_ui::feedback::spinner(cv, sb.0 + sb.2 / 2.0, sb.1 + sb.3 / 2.0, 14.0, p.spin, lite_core::theme::c("palette.muted"));
        } else {
            hudmenu::icon_button(cv, sb, "ui/refresh", (p.hover)(SCAN), !can_scan);
        }
        if can_scan {
            self.zones.push((sb, SCAN));
        }
        if s.present && s.enabled {
            let hb = (sb.0 - sb.2 - 4.0, sb.1, sb.2, sb.3);
            hudmenu::icon_button(cv, hb, "ui/plus", (p.hover)(HIDDEN), busy);
            if !busy {
                self.zones.push((hb, HIDDEN));
            }
        }
        y += hudmenu::LABEL_H;
        if s.networks.is_empty() {
            hudmenu::note(cv, p.text, x, y, w, i18n::t("net.noneFound"));
            y += hudmenu::ROW_SUB_H;
        }
        let profiles = s.saved.clone();
        for (i, n) in s.networks.iter().enumerate() {
            if y + hudmenu::ROW_SUB_H > bottom {
                break;
            }
            let rr = (x, y, w, hudmenu::ROW_SUB_H);
            let id = NET + i as u32;
            let sub = Self::sub_of(n);
            let title = if n.ssid.is_empty() { i18n::t("net.hiddenNetwork").to_string() } else { n.ssid.clone() };
            let pct = format!("{}%", n.strength);
            let connecting = self.sh.is_busy(&format!("connect:{}", n.ssid));
            let icon = ["hud/wifi-0", "hud/wifi-1", "hud/wifi-2", "hud/wifi-3", "hud/wifi-4"][n.level() as usize];
            if n.active {
                let saved = profiles.iter().any(|p| p.ssid == n.ssid);
                let buttons: Vec<&str> = if saved { vec!["ui/trash", "ui/close"] } else { vec!["ui/close"] };
                let hov = if saved { vec![(p.hover)(FORGET_ACTIVE), (p.hover)(DISCONNECT)] } else { vec![(p.hover)(DISCONNECT)] };
                let rects = hudmenu::row(cv, p.text, rr, &Row { icon, title: &title, sub: Some(&sub), selected: true, buttons: &buttons, button_hover: &hov, ..Default::default() });
                if saved {
                    self.zones.push((rects[0], FORGET_ACTIVE));
                    self.zones.push((rects[1], DISCONNECT));
                } else if let Some(r0) = rects.first() {
                    self.zones.push((*r0, DISCONNECT));
                }
            } else {
                hudmenu::row(
                    cv,
                    p.text,
                    rr,
                    &Row {
                        icon,
                        title: &title,
                        sub: Some(&sub),
                        value: Some(&pct),
                        lock: n.secured,
                        action: !busy,
                        hover: (p.hover)(id),
                        busy: connecting.then_some(p.spin),
                        ..Default::default()
                    },
                );
                if !busy {
                    self.zones.push((rr, id));
                }
            }
            y += hudmenu::ROW_SUB_H;
        }

        let saved = Self::visible_saved(&s);
        if !saved.is_empty() && y + hudmenu::GAP + hudmenu::LABEL_H + hudmenu::ROW_SUB_H <= bottom {
            y += hudmenu::GAP;
            hudmenu::label(cv, p.text, x, y, w, i18n::t("net.saved"), None);
            y += hudmenu::LABEL_H;
            for (i, sv) in saved.iter().enumerate() {
                if y + hudmenu::ROW_SUB_H > bottom {
                    break;
                }
                let rr = (x, y, w, hudmenu::ROW_SUB_H);
                let sub = i18n::t(if sv.autoconnect { "net.autoconnect" } else { "net.manual" });
                let hov = [(p.hover)(FORGET + i as u32)];
                let rects = hudmenu::row(cv, p.text, rr, &Row { icon: "ui/lock", title: &sv.ssid, sub: Some(sub), action: !busy, hover: (p.hover)(SAVED + i as u32), buttons: &["ui/trash"], button_hover: &hov, ..Default::default() });
                self.zones.push((rr, SAVED + i as u32));
                self.zones.push((rects[0], FORGET + i as u32));
                y += hudmenu::ROW_SUB_H;
            }
        }

        if !s.wired.is_empty() && y + hudmenu::GAP + hudmenu::LABEL_H + hudmenu::ROW_SUB_H <= bottom {
            y += hudmenu::GAP;
            hudmenu::label(cv, p.text, x, y, w, i18n::t("net.wired"), None);
            y += hudmenu::LABEL_H;
            for l in &s.wired {
                if y + hudmenu::ROW_SUB_H > bottom {
                    break;
                }
                let sub = [Some(i18n::t(if l.up { "net.up" } else { "net.down" }).to_string()), l.speed.map(|v| format!("{v} Mb/s"))].into_iter().flatten().collect::<Vec<_>>().join(" · ");
                hudmenu::row(cv, p.text, (x, y, w, hudmenu::ROW_SUB_H), &Row { icon: "hud/ethernet", title: &l.name, sub: Some(&sub), ..Default::default() });
                y += hudmenu::ROW_SUB_H;
            }
        }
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

    fn zones(&self) -> &[(R, u32)] {
        &self.zones
    }

    fn press(&mut self, id: u32, _x: f32, _y: f32) -> Out {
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
