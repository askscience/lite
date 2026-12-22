//! lite-quick: the top bar's status menus, as LiteAura's (`clockMenu.js`,
//! `weatherMenu.js`, `networkMenu.js`, `bluetoothMenu.js`, `audioMenu.js`,
//! `batteryMenu.js`).
//!
//! One process hosts them all and shows one at a time, under the bar button that
//! asked: `lite-quick toggle <menu> [x w]`, where `x w` is the button's place on
//! the bar. Menus: `calendar`, `weather`, `network`, `bluetooth`, `sound`,
//! `battery`. A bare `open` or `toggle` (the old quick panel) opens `sound`.
//!
//! It also answers the sound and light keys ([`osd`]).
//!
//! The menus' state is read when one opens and watched only while it is open;
//! worker threads (a scan, a connection) wake the host with `refresh <menu>`.

mod battery;
mod bluetooth;
mod calendar;
mod menu;
mod network;
mod osd;
mod sound;
mod weather;

use std::time::{Duration, Instant};

use lite_core::bus;
use lite_core::overlay::Overlay;
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::feedback::{spinner_angle, Toast};
use lite_ui::{hudmenu, i18n, inside, keys, Canvas, Key, Text, R};

use menu::{hit, Menu, Out, Paint};

const KINDS: [&str; 6] = ["calendar", "weather", "network", "bluetooth", "sound", "battery"];
const SOUND: usize = 4;

/// The gap between the bar and a popup, and the screen edge margin.
const MARGIN: f32 = 6.0;

fn kind_index(name: &str) -> Option<usize> {
    KINDS.iter().position(|k| *k == name)
}

/// A bar button's x and width.
type Anchor = Option<(f32, f32)>;

/// `toggle network 900 40` → (verb, menu, the bar button's place).
pub fn parse(msg: &str) -> Option<(&str, usize, Anchor)> {
    let mut it = msg.split_whitespace();
    let verb = it.next()?;
    let kind = match it.next() {
        Some(k) => kind_index(k)?,
        None => SOUND,
    };
    let anchor = match (it.next().and_then(|v| v.parse().ok()), it.next().and_then(|v| v.parse().ok())) {
        (Some(x), Some(w)) => Some((x, w)),
        _ => None,
    };
    Some((verb, kind, anchor))
}

struct Quick {
    ov: Overlay,
    text: Text,
    menus: Vec<Box<dyn Menu>>,
    kind: usize,
    anchor: Option<(f32, f32)>,
    popup: Option<R>,
    fx: Fades<u32>,
    fx_running: bool,
    pressed: bool,
    toast: Toast,
    started: Instant,
    osd: osd::Osd,
}

impl Quick {
    fn menu(&mut self) -> &mut dyn Menu {
        self.menus[self.kind].as_mut()
    }

    fn repaint(&mut self, cx: &mut Cx<Self>) {
        if let Some(id) = self.ov.id.filter(|_| self.ov.is_open()) {
            cx.mark(id);
        }
    }

    fn open(&mut self, cx: &mut Cx<Self>, kind: usize, anchor: Option<(f32, f32)>) {
        if self.ov.is_open() && kind == self.kind {
            return;
        }
        if self.ov.is_open() {
            self.menu().close();
        }
        self.kind = kind;
        if anchor.is_some() {
            self.anchor = anchor;
        }
        self.fx.reset();
        self.toast.hide();
        self.pressed = false;
        self.menu().open();
        self.ov.open(cx);
        // After the overlay's own `opened lite-quick`: which bar button to light.
        bus::send(bus::BAR, &format!("opened {}:{}", bus::QUICK, KINDS[kind]));
        self.repaint(cx);
    }

    fn close(&mut self, cx: &mut Cx<Self>) {
        if self.ov.is_open() {
            self.menu().close();
            self.pressed = false;
            self.ov.close(cx);
        }
    }

    fn apply(&mut self, cx: &mut Cx<Self>, out: Out) {
        match out {
            Out::None => {}
            Out::Repaint => self.repaint(cx),
            Out::Close => self.close(cx),
            Out::Toast(msg, error) => {
                self.toast.show(msg, error);
                self.repaint(cx);
            }
        }
    }

    fn press(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        let k = self.kind;
        if self.menus[k].has_dialog() {
            let out = self.menus[k].press_dialog(&self.text, x, y);
            return self.apply(cx, out);
        }
        if !self.popup.is_some_and(|r| inside(r, x, y)) {
            return self.close(cx);
        }
        let Some(id) = hit(self.menus[k].zones(), x, y) else { return };
        self.pressed = true;
        let out = self.menus[k].press(id, x, y);
        self.apply(cx, out);
    }

    fn paint_menu(&mut self, cv: &mut Canvas) {
        let (w, h) = (cv.width() as f32, cv.height() as f32);
        let menu = self.menus[self.kind].as_mut();
        let size = (menu.width(), menu.height(&self.text, h - 2.0 * MARGIN));
        let anchor = self.anchor.unwrap_or((w - MARGIN - size.0, size.0));
        let r = hudmenu::place(anchor, size, w, MARGIN, menu.right_aligned(), MARGIN);
        self.popup = Some(r);
        let fx = &self.fx;
        let hover = |id: u32| fx.get(id);
        let mut p = Paint { text: &mut self.text, hover: &hover, spin: spinner_angle(self.started.elapsed()), win: (w, h) };
        menu.paint(cv, &mut p, r);
        if self.toast.shown() {
            let t = self.toast.place(p.text, w, h);
            self.toast.rect = Some(((r.0 + (r.2 - t.2) / 2.0).round(), r.1 + r.3 + 8.0, t.2, t.3));
            self.toast.paint(cv, p.text);
        }
        if menu.has_dialog() {
            menu.paint_dialog(cv, &mut p);
        }
    }
}

impl App for Quick {
    fn paint(&mut self, id: Id, cv: &mut Canvas) {
        if self.osd.is(id) {
            return self.osd.paint(cv, &mut self.text);
        }
        let mut ov = std::mem::replace(&mut self.ov, Overlay::new("lite-quick", "panel.menu_backdrop"));
        ov.paint(cv, |cv| self.paint_menu(cv));
        self.ov = ov;
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if !self.ov.is(id) || !self.ov.is_open() {
            return;
        }
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                if self.pressed {
                    let out = self.menu().drag(x);
                    return self.apply(cx, out);
                }
                let k = self.kind;
                let h = if self.menus[k].has_dialog() { None } else { hit(self.menus[k].zones(), x, y) };
                if self.fx.current() != h {
                    self.fx.hover(h);
                    self.repaint(cx);
                }
            }
            Pointer::Leave => {
                self.fx.hover(None);
            }
            Pointer::Press { button: BTN_LEFT, x, y } => self.press(cx, x, y),
            Pointer::Release { button: BTN_LEFT, x, .. } if self.pressed => {
                self.pressed = false;
                let out = self.menu().release(x);
                self.apply(cx, out);
            }
            _ => {}
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if !self.ov.is_open() {
            return;
        }
        match self.menu().key(k) {
            Some(out) => self.apply(cx, out),
            None if k.code == keys::code::ESC => self.close(cx),
            None => {}
        }
    }

    fn key_repeat(&self) -> bool {
        // Typing a passphrase.
        true
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        if self.osd.message(cx, msg) {
            return;
        }
        if let Some(kind) = msg.strip_prefix("refresh ") {
            let Some(k) = kind_index(kind.trim()) else { return };
            if k == self.kind && self.ov.is_open() && self.menus[k].refresh() {
                for (m, e) in self.menus[k].toasts() {
                    self.toast.show(m, e);
                }
                self.repaint(cx);
            }
            return;
        }
        let Some((verb, kind, anchor)) = parse(msg) else { return };
        match verb {
            "open" => self.open(cx, kind, anchor),
            "close" => self.close(cx),
            "toggle" if self.ov.is_open() && kind == self.kind => self.close(cx),
            "toggle" => self.open(cx, kind, anchor),
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        self.ov.tick(cx);
        self.osd.tick(cx);
        self.fx_running = !self.fx.running().is_empty();
        let animating = self.ov.is_open() && self.menus[self.kind].animating();
        if self.fx_running || animating || self.toast.expire(Instant::now()) {
            self.repaint(cx);
        }
    }

    fn animating(&self, id: Id) -> bool {
        self.ov.is(id) && (self.ov.animating() || self.fx_running || (self.ov.is_open() && self.menus[self.kind].animating()))
    }

    fn wake_in(&self) -> Option<Duration> {
        let osd = self.osd.wake_in();
        if !self.ov.is_open() {
            return osd;
        }
        let toast = self.toast.deadline().map(|t| t.saturating_duration_since(Instant::now()));
        [self.menus[self.kind].wake_in(), toast, osd].into_iter().flatten().min()
    }

    fn fds(&self) -> Vec<std::os::fd::BorrowedFd<'_>> {
        if !self.ov.is_open() {
            return Vec::new();
        }
        self.menus[self.kind].fd().into_iter().collect()
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, _index: usize) {
        if self.menu().fd_ready() {
            self.repaint(cx);
        }
    }
}

fn main() {
    // The shell theme keys and built-in themes, before anything draws.
    lite_core::theme::init();
    i18n::load("lite-quick", include_str!("../i18n/en.json"));
    let args = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
    let mut start = None;
    if !args.is_empty() {
        // The running host takes the command; else start, open when asked to.
        if bus::send(bus::QUICK, &args) {
            return;
        }
        start = parse(&args).filter(|(v, _, _)| matches!(*v, "open" | "toggle")).map(|(_, k, a)| (k, a));
        if start.is_none() {
            return;
        }
    }
    app::run(bus::QUICK, |cx: &mut Cx<Quick>| {
        let mut q = Quick {
            ov: Overlay::new("lite-quick", "panel.menu_backdrop"),
            text: Text::new(),
            menus: vec![
                Box::new(calendar::CalendarMenu::new()),
                Box::new(weather::WeatherMenu::new()),
                Box::new(network::NetworkMenu::new()),
                Box::new(bluetooth::BluetoothMenu::new()),
                Box::new(sound::Sound::new()),
                Box::new(battery::BatteryMenu::new()),
            ],
            kind: SOUND,
            anchor: None,
            popup: None,
            fx: Fades::default(),
            fx_running: false,
            pressed: false,
            toast: Toast::default(),
            started: Instant::now(),
            osd: Default::default(),
        };
        if let Some((kind, anchor)) = start {
            q.open(cx, kind, anchor);
        }
        q
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_commands() {
        assert_eq!(parse("toggle network 900 40"), Some(("toggle", 2, Some((900.0, 40.0)))));
        assert_eq!(parse("open"), Some(("open", SOUND, None)));
        assert_eq!(parse("toggle calendar"), Some(("toggle", 0, None)));
        assert_eq!(parse("toggle nothing"), None);
    }
}
