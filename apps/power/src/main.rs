//! lite-power: the power menu under the bar's power button, in the look of the bar's
//! other menus and in the tone of the window in use.
//!
//! Lock, suspend, log out, restart and shut down. Suspend locks the screen first;
//! restart and shut down go through systemd-logind where the system runs systemd,
//! otherwise through `doas -n lite-powerctl` from the lite-session package
//! (`lite_core::system`, `docs/install.md`).
//!
//! Restart and shut down ask first. What the machine cannot do (sleep in a virtual
//! machine, say) is not offered: the kernel and logind tell.
//!
//! `lite-power open|close|toggle` controls the running menu (or starts it open).

use lite_core::overlay::Overlay;
use lite_core::{bus, system};
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::dialog::Confirm;
use lite_ui::menu::{Click, ContextMenu, Entry, Item as Row, Nav};
use lite_ui::{i18n, inside, keys, Canvas, Key, Text, R};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Item {
    Lock,
    Suspend,
    Logout,
    Reboot,
    Poweroff,
}

/// The buttons of the question.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Answer {
    Cancel,
    Yes,
}

/// The items, their names in the catalog and their icons.
const ITEMS: [(Item, &str, &str); 5] = [
    (Item::Lock, "lock", "ui/lock"),
    (Item::Suspend, "suspend", "ui/suspend"),
    (Item::Logout, "logout", "ui/walk"),
    (Item::Reboot, "reboot", "ui/refresh"),
    (Item::Poweroff, "poweroff", "ui/power"),
];

/// What this machine can do, of [`ITEMS`].
fn possible() -> Vec<Item> {
    let mut can = vec![lite_core::system::can_sleep(), true, true];
    // logind knows better, where it runs: "na" when there is no way.
    if let Ok(mut bus) = lite_sys::dbus::Bus::system() {
        bus.timeout = std::time::Duration::from_millis(400);
        for (can, ask) in can.iter_mut().zip(["CanSuspend", "CanReboot", "CanPowerOff"]) {
            match bus.call("org.freedesktop.login1", "/org/freedesktop/login1", "org.freedesktop.login1.Manager", ask, vec![]) {
                Ok(a) => *can &= a.first().and_then(|v| v.as_str()) != Some("na"),
                Err(_) => break,
            }
        }
    }
    let keep = |i: Item| match i {
        Item::Suspend => can[0],
        Item::Reboot => can[1],
        Item::Poweroff => can[2],
        _ => true,
    };
    ITEMS.into_iter().map(|i| i.0).filter(|i| keep(*i)).collect()
}

/// The rows of the menu: the id of one is its place in [`ITEMS`].
fn rows(items: &[Item]) -> Vec<Entry> {
    let row = |(i, (_, key, icon)): (usize, (Item, &'static str, &'static str))| Entry::Item(Row::new(i as u32, i18n::tn("lite.power", key), icon));
    ITEMS.into_iter().enumerate().filter(|(_, (i, ..))| items.contains(i)).map(row).collect()
}

/// The gap between the bar and the menu.
const TOP: f32 = 6.0;

struct Power {
    ov: Overlay,
    text: Text,
    items: Vec<Item>,
    menu: Option<ContextMenu>,
    /// The size of the surface it was laid out in.
    win: (f32, f32),
    /// Restart or shut down, waiting for a yes.
    ask: Option<(Item, Confirm)>,
    fx: Fades<Answer>,
    fx_running: bool,
}

impl Power {
    fn open(&mut self, cx: &mut Cx<Self>) {
        if !self.ov.is_open() {
            self.fx.reset();
            self.ask = None;
            self.items = possible();
            self.menu = None;
            self.ov.open(cx);
            self.ov.take_tone(cx, None);
        }
    }

    fn mark(&self, cx: &mut Cx<Self>) {
        if let Some(id) = self.ov.id {
            cx.mark(id);
        }
    }

    fn paint_menu(&mut self, cv: &mut Canvas) {
        let win = (cv.width() as f32, cv.height() as f32);
        if self.win != win || self.menu.is_none() {
            self.win = win;
            let lit = self.menu.take().and_then(|m| m.hover);
            let mut m = ContextMenu::bar(&self.text, rows(&self.items), win.0, TOP, win);
            m.hover = lit;
            self.menu = Some(m);
        }
        if let Some(m) = &self.menu {
            m.paint(cv, &mut self.text);
        }
        if let Some((_, q)) = &mut self.ask {
            q.layout(&self.text, win.0, win.1);
            q.paint(cv, &mut self.text, (0.0, 0.0, win.0, win.1), [self.fx.get(Answer::Cancel), self.fx.get(Answer::Yes)]);
        }
    }

    fn answer_at(&self, x: f32, y: f32) -> Option<Answer> {
        let (_, q) = self.ask.as_ref()?;
        if inside(q.cancel_r, x, y) {
            return Some(Answer::Cancel);
        }
        inside(q.ok_r, x, y).then_some(Answer::Yes)
    }

    fn answer(&mut self, cx: &mut Cx<Self>, a: Answer) {
        let Some((item, _)) = self.ask.take() else { return };
        self.fx.reset();
        if a == Answer::Cancel {
            return self.mark(cx);
        }
        self.ov.close(cx);
        if item == Item::Reboot { system::reboot() } else { system::poweroff() }
    }

    fn run(&mut self, cx: &mut Cx<Self>, item: Item) {
        let (title, body, ok) = match item {
            Item::Reboot => ("power.restartConfirmTitle", "power.restartConfirmBody", "lite.power.reboot"),
            Item::Poweroff => ("power.powerOffConfirmTitle", "power.powerOffConfirmBody", "lite.power.poweroff"),
            _ => {
                self.ov.close(cx);
                return match item {
                    Item::Lock => system::lock(),
                    Item::Suspend => system::suspend(),
                    _ => system::logout(),
                };
            }
        };
        let q = Confirm::new(format!("{} {}", i18n::t(title), i18n::t(body)), i18n::t(ok), i18n::t("common.cancel"), item == Item::Poweroff);
        self.ask = Some((item, q));
        self.fx.reset();
        self.mark(cx);
    }

    /// The lit row is another: paints the two.
    fn relit(&self, cx: &mut Cx<Self>, before: Option<R>) {
        let (Some(id), Some(m)) = (self.ov.id, &self.menu) else { return };
        for r in [before, m.lit()].into_iter().flatten() {
            cx.mark_area(id, r);
        }
    }
}

fn item_of(id: u32) -> Option<Item> {
    ITEMS.get(id as usize).map(|i| i.0)
}

impl App for Power {
    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        let mut ov = std::mem::replace(&mut self.ov, Overlay::new("lite-power", "panel.menu_backdrop"));
        ov.paint(cv, |cv| self.paint_menu(cv));
        self.ov = ov;
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if !self.ov.is(id) || !self.ov.is_open() {
            return;
        }
        if self.ask.is_some() {
            match ev {
                Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                    let h = self.answer_at(x, y);
                    self.fx.hover(h);
                }
                Pointer::Leave => {
                    self.fx.hover(None);
                }
                Pointer::Press { button: BTN_LEFT, x, y } => match self.answer_at(x, y) {
                    Some(a) => self.answer(cx, a),
                    None if !self.ask.as_ref().is_some_and(|(_, q)| inside(q.card, x, y)) => self.ov.close(cx),
                    None => {}
                },
                _ => {}
            }
            return;
        }
        let Some(m) = self.menu.as_mut() else { return };
        let lit = m.lit();
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                if m.pointer(&self.text, x, y) {
                    self.relit(cx, lit);
                }
            }
            Pointer::Leave => {
                m.hover = None;
                self.relit(cx, lit);
            }
            Pointer::Press { button: BTN_LEFT, x, y } => match m.click(&self.text, x, y) {
                Click::Item(i) => {
                    if let Some(item) = item_of(i) {
                        self.run(cx, item);
                    }
                }
                Click::Outside => self.ov.close(cx),
                Click::Inside => {}
            },
            _ => {}
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if !self.ov.is_open() {
            return;
        }
        if self.ask.is_some() {
            return match k.code {
                keys::code::ESC => self.answer(cx, Answer::Cancel),
                keys::code::ENTER => self.answer(cx, Answer::Yes),
                _ => {}
            };
        }
        let Some(m) = self.menu.as_mut() else {
            if k.code == keys::code::ESC {
                self.ov.close(cx);
            }
            return;
        };
        let lit = m.lit();
        match m.key(&self.text, &k) {
            Nav::Item(i) => {
                if let Some(item) = item_of(i) {
                    self.run(cx, item);
                }
            }
            Nav::Moved => self.relit(cx, lit),
            Nav::Close => self.ov.close(cx),
            _ => {}
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        match msg {
            _ if self.ov.message(cx, msg) => {}
            "open" => self.open(cx),
            "close" => self.ov.close(cx),
            "toggle" if self.ov.is_open() => self.ov.close(cx),
            "toggle" => self.open(cx),
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        self.ov.tick(cx);
        let running = self.fx.running();
        self.fx_running = !running.is_empty();
        let (Some(id), Some((_, q))) = (self.ov.id.filter(|_| self.ov.is_open() && !self.ov.cpu_fade()), &self.ask) else { return };
        for a in running {
            let r = if a == Answer::Yes { q.ok_r } else { q.cancel_r };
            cx.mark_area(id, lite_ui::geom::inflate(r, 2.0));
        }
    }

    fn animating(&self, id: Id) -> bool {
        self.ov.is(id) && (self.ov.animating() || self.fx_running)
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.menu = None;
        cx.mark_all();
    }
}

fn main() {
    // The shell theme keys and built-in themes, before anything draws.
    lite_core::theme::init();
    i18n::load("lite-power", include_str!("../i18n/en.json"));
    let start_open = bus::panel_command_line(bus::POWER);
    app::run(bus::POWER, |cx: &mut Cx<Power>| {
        let mut p = Power {
            ov: Overlay::new("lite-power", "panel.menu_backdrop"),
            text: Text::new(),
            items: Vec::new(),
            menu: None,
            win: (0.0, 0.0),
            ask: None,
            fx: Fades::default(),
            fx_running: false,
        };
        if start_open {
            p.open(cx);
        }
        p
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_machine_offers_what_it_can_do() {
        i18n::load_str(include_str!("../i18n/en.json"), None);
        let v = rows(&[Item::Lock, Item::Logout, Item::Poweroff]);
        let items: Vec<(Option<Item>, &str)> = v.iter().filter_map(|e| if let Entry::Item(i) = e { Some((item_of(i.id), i.label.as_str())) } else { None }).collect();
        assert_eq!(items, [(Some(Item::Lock), "Lock"), (Some(Item::Logout), "Log out"), (Some(Item::Poweroff), "Shut down")]);
        assert_eq!(item_of(9), None);
    }
}
