//! lite-power: the power menu under the bar's power button.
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
use lite_core::theme::{c, card, n};
use lite_core::{bus, system};
use lite_ui::i18n;
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::canvas::fill_rect;
use lite_ui::dialog::Confirm;
use lite_ui::{icons, inside, keys, widgets, Canvas, Key, Text, Weight, R};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Item {
    Lock,
    Suspend,
    Logout,
    Reboot,
    Poweroff,
    /// The question's buttons.
    Cancel,
    Yes,
}

const ITEMS: [(Item, &str); 5] = [
    (Item::Lock, "lock"),
    (Item::Suspend, "suspend"),
    (Item::Logout, "logout"),
    (Item::Reboot, "reboot"),
    (Item::Poweroff, "poweroff"),
];

/// What this machine can do, of [`ITEMS`].
fn possible() -> Vec<(Item, &'static str)> {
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
    ITEMS.into_iter().filter(|(i, _)| keep(*i)).collect()
}

struct View {
    text: Text,
    items: Vec<(Item, &'static str)>,
    /// The item the arrows chose.
    chosen: Option<usize>,
    /// Restart or shut down, waiting for a yes.
    ask: Option<(Item, Confirm)>,
    hits: Vec<(R, Item)>,
    panel: Option<R>,
    fx: Fades<Item>,
}

impl View {
    fn paint(&mut self, cv: &mut Canvas) {
        self.hits.clear();
        let w = cv.width() as f32;
        let pw = 230.0;
        let ih = 40.0;
        let ph = 8.0 + ih * self.items.len() as f32 + 9.0 + 8.0;
        let r = (w - 12.0 - pw, 6.0, pw, ph);
        card(cv, r);
        self.panel = Some(r);
        let mut y = r.1 + 8.0;
        let line = self.items.iter().position(|(i, _)| matches!(i, Item::Reboot | Item::Poweroff));
        for (k, (item, key)) in self.items.clone().into_iter().enumerate() {
            if Some(k) == line {
                fill_rect(cv, r.0 + 14.0, y + 4.0, pw - 28.0, 1.0, c("panel.separator"));
                y += 9.0;
            }
            let ir = (r.0 + 6.0, y, pw - 12.0, ih);
            let hv = if self.chosen == Some(k) { 1.0 } else { self.fx.get(item) };
            widgets::highlight(cv, ir, 10.0, n("panel.hover"), hv);
            let (icx, icy) = (ir.0 + 22.0, y + ih / 2.0);
            let col = if item == Item::Poweroff { c("power.poweroff") } else { c("panel.label") };
            // LiteAura's power menu glyphs; log out has none in the catalog.
            let glyph: icons::IconFn = match item {
                Item::Lock => icons::lock,
                Item::Suspend => icons::suspend,
                Item::Logout => icons::logout,
                Item::Reboot => icons::refresh,
                _ => icons::power,
            };
            glyph(cv, icx, icy, 18.0, col);
            self.text.draw(cv, i18n::tn("lite.power", key), ir.0 + 44.0, y + 25.0, 14.0, Weight::Regular, col);
            self.hits.push((ir, item));
            y += ih;
        }
        if let Some((_, q)) = &mut self.ask {
            let h = cv.height() as f32;
            q.layout(&self.text, w, h);
            q.paint(cv, &mut self.text, (0.0, 0.0, w, h), [self.fx.get(Item::Cancel), self.fx.get(Item::Yes)]);
            self.hits = vec![(q.cancel_r, Item::Cancel), (q.ok_r, Item::Yes)];
            self.panel = Some(q.card);
        }
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<Item> {
        self.hits.iter().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }
}

struct Power {
    ov: Overlay,
    v: View,
    fx_running: bool,
}

impl Power {
    fn open(&mut self, cx: &mut Cx<Self>) {
        if !self.ov.is_open() {
            self.v.fx.reset();
            self.v.chosen = None;
            self.v.ask = None;
            self.v.items = possible();
            self.ov.open(cx);
        }
    }

    fn mark(&self, cx: &mut Cx<Self>) {
        if let Some(id) = self.ov.id {
            cx.mark(id);
        }
    }

    fn run(&mut self, cx: &mut Cx<Self>, item: Item) {
        let (title, body) = match item {
            Item::Reboot if self.v.ask.is_none() => ("power.restartConfirmTitle", "power.restartConfirmBody"),
            Item::Poweroff if self.v.ask.is_none() => ("power.powerOffConfirmTitle", "power.powerOffConfirmBody"),
            Item::Cancel => {
                self.v.ask = None;
                self.v.fx.reset();
                return self.mark(cx);
            }
            Item::Yes => {
                let Some((what, _)) = self.v.ask.take() else { return };
                self.ov.close(cx);
                return if what == Item::Reboot { system::reboot() } else { system::poweroff() };
            }
            _ => {
                self.ov.close(cx);
                return match item {
                    Item::Lock => system::lock(),
                    Item::Suspend => system::suspend(),
                    Item::Logout => system::logout(),
                    _ => {}
                };
            }
        };
        let ok = i18n::tn("lite.power", if item == Item::Reboot { "reboot" } else { "poweroff" });
        let q = Confirm::new(format!("{} {}", i18n::t(title), i18n::t(body)), ok, i18n::t("common.cancel"), item == Item::Poweroff);
        self.v.ask = Some((item, q));
        self.v.fx.reset();
        self.mark(cx);
    }
}

impl App for Power {
    fn targets(&self, _id: Id, out: &mut lite_ui::nav::Targets) {
        out.hits(&self.v.hits);
    }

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
                let h = self.v.hit_at(x, y);
                self.v.fx.hover(h);
            }
            Pointer::Leave => {
                self.v.fx.hover(None);
            }
            Pointer::Press { button: BTN_LEFT, x, y } => match self.v.hit_at(x, y) {
                Some(item) => self.run(cx, item),
                None if !self.v.panel.is_some_and(|r| inside(r, x, y)) => self.ov.close(cx),
                None => {}
            },
            _ => {}
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if !self.ov.is_open() {
            return;
        }
        let n = self.v.items.len();
        match k.code {
            keys::code::ESC if self.v.ask.is_some() => self.run(cx, Item::Cancel),
            keys::code::ESC => self.ov.close(cx),
            keys::code::ENTER if self.v.ask.is_some() => self.run(cx, Item::Yes),
            keys::code::ENTER => {
                if let Some(&(item, _)) = self.v.chosen.and_then(|i| self.v.items.get(i)) {
                    self.run(cx, item);
                }
            }
            keys::code::DOWN | keys::code::UP if self.v.ask.is_none() && n > 0 => {
                let up = k.code == keys::code::UP;
                self.v.chosen = Some(match self.v.chosen {
                    None => if up { n - 1 } else { 0 },
                    Some(i) => (i + if up { n - 1 } else { 1 }) % n,
                });
                self.mark(cx);
            }
            _ => {}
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
                if let Some(&(r, _)) = self.v.hits.iter().find(|(_, x)| *x == h) {
                    cx.mark_area(id, lite_ui::geom::inflate(r, 2.0));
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
    i18n::load("lite-power", include_str!("../i18n/en.json"));
    let start_open = bus::panel_command_line(bus::POWER);
    app::run(bus::POWER, |cx: &mut Cx<Power>| {
        let mut p = Power {
            ov: Overlay::new("lite-power", "panel.backdrop"),
            v: View { text: Text::new(), items: Vec::new(), chosen: None, ask: None, hits: Vec::new(), panel: None, fx: Fades::default() },
            fx_running: false,
        };
        if start_open {
            p.open(cx);
        }
        p
    });
}
