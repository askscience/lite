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
//! Each menu says what it shows as a list of lite-ui's [`hudmenu::Part`]s; the host lays
//! them out, and paints only what changed since. They stand in the tone of the window in
//! use ([`Overlay::take_tone`]).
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
use lite_ui::hudmenu::{Fresh, Sheet};
use lite_ui::feedback::{spinner_angle, Toast};
use lite_ui::{hudmenu, i18n, inside, keys, Canvas, Key, Text};

use menu::{Menu, Out, Paint};

const KINDS: [&str; 6] = ["calendar", "weather", "network", "bluetooth", "sound", "battery"];
const SOUND: usize = 4;

/// The gap between the bar and a popup.
const TOP: f32 = 6.0;

fn kind_index(name: &str) -> Option<usize> {
    KINDS.iter().position(|k| *k == name)
}

/// A bar button's x and width.
type Anchor = Option<(f32, f32)>;

/// `toggle network 900 40 lite-music` → (verb, menu, the bar button's place, the app of
/// the window in use).
pub fn parse(msg: &str) -> Option<(&str, usize, Anchor, Option<&str>)> {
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
    Some((verb, kind, anchor, it.next()))
}

struct Quick {
    ov: Overlay,
    text: Text,
    menus: Vec<Box<dyn Menu>>,
    kind: usize,
    anchor: Option<(f32, f32)>,
    /// The open menu, laid out.
    sheet: Sheet,
    /// The size of the surface, once it is known.
    win: (f32, f32),
    /// It was painted with a dialog over it.
    dialog: bool,
    scrolling: bool,
    fx: Fades<u32>,
    fx_running: bool,
    /// What the pointer holds: a slider, or something else.
    pressed: Option<u32>,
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

    /// Lays out what the open menu shows now.
    fn lay_out(&mut self) -> Fresh {
        let (w, h) = self.win;
        if w <= 0.0 {
            return Fresh::Same;
        }
        let parts = self.menus[self.kind].parts();
        let fresh = self.sheet.show(&self.text, parts, hudmenu::WIDTH.min(w - 2.0 * hudmenu::EDGE), h - TOP - hudmenu::EDGE);
        if fresh == Fresh::All {
            let size = self.sheet.size();
            let anchor = self.anchor.unwrap_or((w - hudmenu::EDGE - size.0, size.0));
            self.sheet.place(&self.text, hudmenu::place(anchor, size, w, TOP, false, hudmenu::EDGE));
        }
        fresh
    }

    /// The open menu's state may have changed: paints what did.
    fn update(&mut self, cx: &mut Cx<Self>) {
        let Some(id) = self.ov.id.filter(|_| self.ov.is_open()) else { return };
        let before = self.sheet.rect();
        let dialog = self.menus[self.kind].has_dialog();
        // A dialog changes with every key, and covers it all.
        if dialog || self.dialog {
            self.lay_out();
            return cx.mark(id);
        }
        match self.lay_out() {
            Fresh::Same => {}
            Fresh::Areas(list) => list.into_iter().for_each(|r| cx.mark_area(id, r)),
            Fresh::All => {
                for r in [before, self.sheet.rect()] {
                    cx.mark_area(id, hudmenu::covers(r));
                }
            }
        }
    }

    fn open(&mut self, cx: &mut Cx<Self>, kind: usize, anchor: Option<(f32, f32)>, over: Option<&str>) {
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
        self.pressed = None;
        self.menu().open();
        let shown = self.ov.is_open();
        self.ov.open(cx);
        if !shown {
            self.ov.take_tone(cx, over);
        }
        self.sheet.reset();
        self.lay_out();
        // After the overlay's own `opened lite-quick`: which bar button to light.
        bus::send(bus::BAR, &format!("opened {}:{}", bus::QUICK, KINDS[kind]));
        self.repaint(cx);
    }

    fn close(&mut self, cx: &mut Cx<Self>) {
        if self.ov.is_open() {
            self.menu().close();
            self.pressed = None;
            self.ov.close(cx);
        }
    }

    fn apply(&mut self, cx: &mut Cx<Self>, out: Out) {
        match out {
            Out::None => {}
            Out::Repaint => self.update(cx),
            Out::Close => self.close(cx),
            Out::Toast(msg, error) => {
                self.toast.show(msg, error);
                self.lay_out();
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
        if !inside(self.sheet.rect(), x, y) {
            return self.close(cx);
        }
        let Some(id) = self.sheet.hit(x, y) else { return };
        self.pressed = Some(id);
        let out = self.menus[k].press(id, self.sheet.along(id, x));
        self.apply(cx, out);
    }

    fn paint_menu(&mut self, cv: &mut Canvas) {
        let win = (cv.width() as f32, cv.height() as f32);
        if self.win != win {
            self.win = win;
            self.sheet.reset();
            self.lay_out();
        }
        let menu = &mut self.menus[self.kind];
        let fx = &self.fx;
        let hover = |id: u32| fx.get(id);
        self.sheet.paint(cv, &mut self.text, &hover, spinner_angle(self.started.elapsed()), |cv, text, id, r| menu.own(cv, text, id, r, &hover));
        if self.toast.shown() {
            let r = self.sheet.rect();
            let t = self.toast.place(&self.text, win.0, win.1);
            // Under the menu, or over its end when that is at the end of the screen.
            let y = (r.1 + r.3 + 8.0).min(win.1 - t.3 - hudmenu::EDGE);
            self.toast.rect = Some(((r.0 + (r.2 - t.2) / 2.0).round().max(hudmenu::EDGE), y, t.2, t.3));
            self.toast.paint(cv, &mut self.text);
        }
        self.dialog = menu.has_dialog();
        if self.dialog {
            menu.paint_dialog(cv, &mut Paint { text: &mut self.text, win });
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
                if let Some(id) = self.pressed {
                    if let Some(at) = self.sheet.along(id, x) {
                        let out = self.menu().drag(at);
                        self.apply(cx, out);
                    }
                    return;
                }
                let h = if self.menu().has_dialog() { None } else { self.sheet.hit(x, y) };
                if self.fx.current() != h {
                    self.fx.hover(h);
                }
            }
            Pointer::Leave => {
                self.fx.hover(None);
            }
            Pointer::Press { button: BTN_LEFT, x, y } => self.press(cx, x, y),
            Pointer::Release { button: BTN_LEFT, x, .. } => {
                let Some(at) = self.pressed.take().and_then(|id| self.sheet.along(id, x)) else { return };
                let out = self.menu().release(at);
                self.apply(cx, out);
            }
            Pointer::Scroll { dy } if !self.menu().has_dialog() => {
                self.scrolling |= self.sheet.scroll(dy);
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
        if self.ov.message(cx, msg) || self.osd.message(cx, msg) {
            return;
        }
        if let Some(kind) = msg.strip_prefix("refresh ") {
            let Some(k) = kind_index(kind.trim()) else { return };
            if k == self.kind && self.ov.is_open() && self.menus[k].refresh() {
                let toasts = self.menus[k].toasts();
                let new = !toasts.is_empty();
                for (m, e) in toasts {
                    self.toast.show(m, e);
                }
                self.update(cx);
                if new {
                    self.repaint(cx);
                }
            }
            return;
        }
        let Some((verb, kind, anchor, over)) = parse(msg) else { return };
        match verb {
            "open" => self.open(cx, kind, anchor, over),
            "close" => self.close(cx),
            "toggle" if self.ov.is_open() && kind == self.kind => self.close(cx),
            "toggle" => self.open(cx, kind, anchor, over),
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        self.ov.tick(cx);
        self.osd.tick(cx);
        let moving = self.fx.running();
        self.fx_running = !moving.is_empty();
        if self.toast.expire(Instant::now()) {
            self.repaint(cx);
        }
        let Some(id) = self.ov.id.filter(|_| self.ov.is_open()) else { return };
        // The clock's seconds.
        if self.menus[self.kind].wake_in().is_some() {
            self.update(cx);
        }
        if self.ov.cpu_fade() {
            return;
        }
        for k in moving {
            if let Some(r) = self.sheet.zone(k) {
                cx.mark_area(id, r);
            }
        }
        if self.scrolling {
            self.scrolling = self.sheet.moving();
            cx.mark_area(id, self.sheet.moved(&self.text));
        }
        if self.menus[self.kind].animating() {
            self.sheet.turning().into_iter().for_each(|r| cx.mark_area(id, r));
        }
    }

    fn animating(&self, id: Id) -> bool {
        self.ov.is(id) && (self.ov.animating() || self.fx_running || self.scrolling || (self.ov.is_open() && self.menus[self.kind].animating()))
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        // Larger text needs more room.
        self.sheet.reset();
        self.lay_out();
        cx.mark_all();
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
            self.update(cx);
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
        start = parse(&args).filter(|p| matches!(p.0, "open" | "toggle")).map(|(_, k, a, o)| (k, a, o.map(str::to_string)));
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
            sheet: Sheet::default(),
            win: (0.0, 0.0),
            dialog: false,
            scrolling: false,
            fx: Fades::default(),
            fx_running: false,
            pressed: None,
            toast: Toast::default(),
            started: Instant::now(),
            osd: Default::default(),
        };
        if let Some((kind, anchor, over)) = start {
            q.open(cx, kind, anchor, over.as_deref());
        }
        q
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_commands() {
        assert_eq!(parse("toggle network 900 40"), Some(("toggle", 2, Some((900.0, 40.0)), None)));
        assert_eq!(parse("toggle network 900 40 lite-music"), Some(("toggle", 2, Some((900.0, 40.0)), Some("lite-music"))));
        assert_eq!(parse("open"), Some(("open", SOUND, None, None)));
        assert_eq!(parse("toggle calendar"), Some(("toggle", 0, None, None)));
        assert_eq!(parse("toggle nothing"), None);
    }
}
