//! lite-power: the power menu under the bar's power button.
//!
//! Lock, suspend, log out, restart and shut down. Suspend locks the screen first;
//! restart and shut down go through systemd-logind where the system runs systemd,
//! otherwise through `doas -n lite-powerctl` from the lite-session package
//! (`lite_core::system`, `docs/install.md`).
//!
//! `lite-power open|close|toggle` controls the running menu (or starts it open).

use lite_core::overlay::Overlay;
use lite_core::theme::{c, card, n};
use lite_core::{bus, system};
use lite_ui::i18n;
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::canvas::fill_rect;
use lite_ui::{icons, inside, keys, widgets, Canvas, Key, Text, Weight, R};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Item {
    Lock,
    Suspend,
    Logout,
    Reboot,
    Poweroff,
}

const ITEMS: [(Item, &str); 5] = [
    (Item::Lock, "lock"),
    (Item::Suspend, "suspend"),
    (Item::Logout, "logout"),
    (Item::Reboot, "reboot"),
    (Item::Poweroff, "poweroff"),
];

struct View {
    text: Text,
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
        let ph = 8.0 + ih * ITEMS.len() as f32 + 9.0 + 8.0;
        let r = (w - 12.0 - pw, 6.0, pw, ph);
        card(cv, r);
        self.panel = Some(r);
        let mut y = r.1 + 8.0;
        for (item, key) in ITEMS {
            if item == Item::Reboot {
                fill_rect(cv, r.0 + 14.0, y + 4.0, pw - 28.0, 1.0, c("panel.separator"));
                y += 9.0;
            }
            let ir = (r.0 + 6.0, y, pw - 12.0, ih);
            let hv = self.fx.get(item);
            widgets::highlight(cv, ir, 10.0, n("panel.hover"), hv);
            let (icx, icy) = (ir.0 + 22.0, y + ih / 2.0);
            let col = if item == Item::Poweroff { c("power.poweroff") } else { c("panel.label") };
            // LiteAura's power menu glyphs; log out has none in the catalog.
            let glyph: icons::IconFn = match item {
                Item::Lock => icons::lock,
                Item::Suspend => icons::suspend,
                Item::Logout => icons::logout,
                Item::Reboot => icons::refresh,
                Item::Poweroff => icons::power,
            };
            glyph(cv, icx, icy, 18.0, col);
            self.text.draw(cv, i18n::tn("lite.power", key), ir.0 + 44.0, y + 25.0, 14.0, Weight::Regular, col);
            self.hits.push((ir, item));
            y += ih;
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
            self.ov.open(cx);
        }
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
                Some(item) => {
                    self.ov.close(cx);
                    match item {
                        Item::Lock => system::lock(),
                        Item::Suspend => system::suspend(),
                        Item::Logout => system::logout(),
                        Item::Reboot => system::reboot(),
                        Item::Poweroff => system::poweroff(),
                    }
                }
                None if !self.v.panel.is_some_and(|r| inside(r, x, y)) => self.ov.close(cx),
                None => {}
            },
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
            v: View { text: Text::new(), hits: Vec::new(), panel: None, fx: Fades::default() },
            fx_running: false,
        };
        if start_open {
            p.open(cx);
        }
        p
    });
}
