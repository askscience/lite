//! lite-settings: the shell settings panel.
//!
//! Dock on or off, intellihide, icon size, background preset and the apps pinned to
//! the dock; a button in the header opens the theme editor (lite-theme). Every change is saved at once to `~/.config/lite/settings.conf` and
//! announced to the dock and the background (`reload`).
//!
//! `lite-settings open|close|toggle` controls the running panel (or starts it open).

use lite_core::apps::{self, App as DesktopApp};
use lite_core::overlay::Overlay;
use lite_core::theme::{accent, app_icon, c, card, dim, fg, n};
use lite_core::{bus, wallpaper, Settings};
use lite_ui::i18n;
use lite_ui::anim::{self, Anim, Ease, Fades};
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::canvas::{fill_circle, fill_rrect, paint as solid};
use lite_ui::tiny_skia::{LineCap, PathBuilder, Pixmap, PixmapPaint, Rect, Stroke, Transform};
use lite_ui::{inside, keys, widgets, Canvas, Key, Text, Weight, R};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Switch {
    Dock,
    Intellihide,
}

/// What a point of the panel does when clicked.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Hit {
    Close,
    /// Opens the theme editor.
    Theme,
    Toggle(Switch),
    Size(usize),
    Wallpaper(usize),
    Pin(usize),
}

struct View {
    text: Text,
    settings: Settings,
    apps: Vec<DesktopApp>,
    hits: Vec<(R, Hit)>,
    panel: Option<R>,
    fx: Fades<Hit>,
    /// Switch positions, sliding between off (0) and on (1).
    switches: [Anim; 2],
    /// Wallpaper thumbnails, painted once.
    thumbs: Vec<Pixmap>,
}

impl View {
    fn paint(&mut self, cv: &mut Canvas) {
        self.hits.clear();
        let (w, h) = (cv.width() as f32, cv.height() as f32);
        let pw = (w - 48.0).min(600.0);
        let ph = (h - 32.0).min(520.0);
        let r = (((w - pw) / 2.0).round(), 16.0, pw, ph);
        card(cv, r);
        self.panel = Some(r);
        let (x0, inner) = (r.0 + 24.0, pw - 48.0);
        let mut y = r.1 + 22.0;

        self.text.draw(cv, i18n::t("lite.settings.settings"), x0, y + 18.0, 18.0, Weight::Medium, c("panel.title"));
        // Close button.
        let cb = (r.0 + pw - 48.0, r.1 + 14.0, 32.0, 32.0);
        widgets::highlight(cv, cb, 16.0, 0.10, self.fx.get(Hit::Close));
        let mut pb = PathBuilder::new();
        let (ccx, ccy, d) = (cb.0 + 16.0, cb.1 + 16.0, 5.5);
        pb.move_to(ccx - d, ccy - d);
        pb.line_to(ccx + d, ccy + d);
        pb.move_to(ccx + d, ccy - d);
        pb.line_to(ccx - d, ccy + d);
        if let Some(p) = pb.finish() {
            let st = Stroke { width: 2.0, line_cap: LineCap::Round, ..Stroke::default() };
            cv.stroke_path(&p, &solid(fg()), &st, Transform::identity(), None);
        }
        self.hits.push((cb, Hit::Close));
        // Theme editor button, left of the close button.
        let tb = (cb.0 - 40.0, cb.1, 32.0, 32.0);
        widgets::highlight(cv, tb, 16.0, 0.10, self.fx.get(Hit::Theme));
        let under = lite_core::theme::card_under(0.0);
        lite_ui::icons::palette(cv, tb.0 + 16.0, tb.1 + 16.0, 20.0, fg(), lite_ui::color::over(under, lite_ui::color::fade(c("control.hover"), 0.10 * self.fx.get(Hit::Theme))));
        self.hits.push((tb, Hit::Theme));
        y += 44.0;

        let section = |v: &mut View, cv: &mut Canvas, y: f32, key: &str| {
            v.text.draw(cv, i18n::tn("lite.settings", key), x0, y + 12.0, 12.0, Weight::Medium, c("panel.section"));
        };
        let row = |v: &mut View, cv: &mut Canvas, y: f32, key: &str, hit: Hit, t: f32| {
            let rr = (x0 - 8.0, y, inner + 16.0, 40.0);
            widgets::highlight(cv, rr, 10.0, 0.05, v.fx.get(hit));
            v.text.draw(cv, i18n::tn("lite.settings", key), x0, y + 25.0, 14.0, Weight::Regular, c("panel.label"));
            widgets::switch(cv, x0 + inner - 40.0, y + 9.0, t);
            v.hits.push((rr, hit));
        };

        // Dock.
        section(self, cv, y, "dock");
        y += 22.0;
        let t = self.switches[0].value();
        row(self, cv, y, "show_dock", Hit::Toggle(Switch::Dock), t);
        y += 42.0;
        let t = self.switches[1].value();
        row(self, cv, y, "intellihide", Hit::Toggle(Switch::Intellihide), t);
        y += 42.0;
        self.text.draw(cv, i18n::t("lite.settings.icon_size"), x0, y + 25.0, 14.0, Weight::Regular, c("panel.label"));
        let seg_w = 78.0;
        let sx = x0 + inner - 3.0 * seg_w;
        fill_rrect(cv, sx, y + 6.0, 3.0 * seg_w, 28.0, 14.0, c("control.segment"));
        for (i, key) in ["small", "medium", "large"].iter().enumerate() {
            let sr = (sx + i as f32 * seg_w, y + 6.0, seg_w, 28.0);
            if self.settings.dock_size == i {
                fill_rrect(cv, sr.0 + 2.0, sr.1 + 2.0, sr.2 - 4.0, sr.3 - 4.0, 12.0, c("control.segment_selected"));
            } else {
                widgets::highlight(cv, (sr.0 + 2.0, sr.1 + 2.0, sr.2 - 4.0, sr.3 - 4.0), 12.0, n("panel.hover"), self.fx.get(Hit::Size(i)));
            }
            let label = i18n::tn("lite.settings", key);
            let lw = self.text.width(label, 13.0, Weight::Regular);
            self.text.draw(cv, label, (sr.0 + (seg_w - lw) / 2.0).round(), sr.1 + 19.0, 13.0, Weight::Regular, c("panel.label"));
            self.hits.push((sr, Hit::Size(i)));
        }
        y += 52.0;

        // Background.
        section(self, cv, y, "background");
        y += 24.0;
        if self.thumbs.is_empty() {
            self.thumbs = (0..wallpaper::PRESETS.len())
                .filter_map(|k| {
                    let mut t = Pixmap::new(96, 54)?;
                    wallpaper::paint(&mut t, k, false);
                    Some(t)
                })
                .collect();
        }
        for i in 0..wallpaper::PRESETS.len() {
            let sw = (x0 + i as f32 * 110.0, y, 96.0, 54.0);
            if let Some(thumb) = self.thumbs.get(i) {
                cv.draw_pixmap(sw.0 as i32, sw.1 as i32, thumb.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
            }
            let hv = self.fx.get(Hit::Wallpaper(i));
            let ring = if self.settings.wallpaper == i {
                Some(accent())
            } else if hv > 0.004 {
                Some(lite_ui::color::fade(c("panel.ring_hover"), hv))
            } else {
                None
            };
            if let Some(c) = ring {
                let mut pb = PathBuilder::new();
                pb.push_rect(Rect::from_xywh(sw.0 - 2.0, sw.1 - 2.0, sw.2 + 4.0, sw.3 + 4.0).unwrap());
                if let Some(p) = pb.finish() {
                    cv.stroke_path(&p, &solid(c), &Stroke { width: 2.0, ..Stroke::default() }, Transform::identity(), None);
                }
            }
            let label = i18n::tn("lite.settings", wallpaper::NAMES[i]);
            self.text.draw(cv, label, sw.0, sw.1 + sw.3 + 17.0, 12.0, Weight::Regular, dim());
            self.hits.push(((sw.0, sw.1, sw.2, sw.3 + 22.0), Hit::Wallpaper(i)));
        }
        y += 54.0 + 32.0;

        // Apps in the dock: every app, the pinned ones marked.
        section(self, cv, y, "dock_apps");
        y += 24.0;
        let cell = 64.0;
        let cols = ((inner + 8.0) / cell).floor().max(1.0) as usize;
        let bottom = r.1 + ph - 12.0;
        for i in 0..self.apps.len() {
            let (col, rr) = (i % cols, i / cols);
            let (cx, cy) = (x0 + col as f32 * cell, y + rr as f32 * (cell + 4.0));
            if cy + cell > bottom {
                break;
            }
            let pinned = self.settings.pinned.contains(&self.apps[i].id);
            let tile = (cx, cy, cell - 8.0, cell - 8.0);
            if pinned {
                fill_rrect(cv, tile.0, tile.1, tile.2, tile.3, 12.0, c("panel.pinned"));
            } else {
                widgets::highlight(cv, tile, 12.0, n("panel.hover"), self.fx.get(Hit::Pin(i)));
            }
            let name = self.apps[i].name.clone();
            app_icon(cv, &mut self.text, Some(&self.apps[i]), &name, cx + 8.0, cy + 8.0, cell - 24.0);
            if pinned {
                fill_circle(cv, tile.0 + tile.2 - 6.0, tile.1 + 6.0, 6.0, accent());
                let mut pb = PathBuilder::new();
                let (kx, ky) = (tile.0 + tile.2 - 6.0, tile.1 + 6.0);
                pb.move_to(kx - 3.0, ky);
                pb.line_to(kx - 1.0, ky + 2.0);
                pb.line_to(kx + 3.0, ky - 2.0);
                if let Some(p) = pb.finish() {
                    let st = Stroke { width: 1.6, line_cap: LineCap::Round, ..Stroke::default() };
                    cv.stroke_path(&p, &solid(c("panel.check")), &st, Transform::identity(), None);
                }
            }
            self.hits.push((tile, Hit::Pin(i)));
        }
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.iter().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }

    fn sync_switches(&mut self, animate: bool) {
        for (i, on) in [self.settings.dock, self.settings.intellihide].into_iter().enumerate() {
            let v = if on { 1.0 } else { 0.0 };
            if animate {
                self.switches[i].to(v, anim::NORMAL, Ease::OutCubic);
            } else {
                self.switches[i].set(v);
            }
        }
    }
}

struct SettingsPanel {
    ov: Overlay,
    v: View,
    fx_running: bool,
}

impl SettingsPanel {
    fn open(&mut self, cx: &mut Cx<Self>) {
        if !self.ov.is_open() {
            self.v.settings = Settings::load();
            self.v.apps = apps::load(i18n::language());
            self.v.sync_switches(false);
            self.v.fx.reset();
            self.ov.open(cx);
        }
    }

    /// Saves the settings and tells the dock and the background.
    fn save(&mut self, cx: &mut Cx<Self>) {
        self.v.settings.save();
        bus::settings_changed();
        if let Some(id) = self.ov.id {
            cx.mark(id);
        }
    }

    fn click(&mut self, cx: &mut Cx<Self>, x: f32, y: f32) {
        let hit = self.v.hit_at(x, y);
        let s = &mut self.v.settings;
        match hit {
            Some(Hit::Close) => return self.ov.close(cx),
            Some(Hit::Theme) => {
                // The editor opens and, as a panel, closes this one.
                bus::send_or_start(bus::THEME, "open");
                return;
            }
            Some(Hit::Toggle(Switch::Dock)) => s.dock = !s.dock,
            Some(Hit::Toggle(Switch::Intellihide)) => s.intellihide = !s.intellihide,
            Some(Hit::Size(i)) => s.dock_size = i,
            Some(Hit::Wallpaper(i)) => s.wallpaper = i,
            Some(Hit::Pin(i)) => {
                let id = self.v.apps[i].id.clone();
                s.toggle_pin(&id);
            }
            None => {
                if !self.v.panel.is_some_and(|r| inside(r, x, y)) {
                    self.ov.close(cx);
                }
                return;
            }
        }
        self.v.sync_switches(true);
        self.save(cx);
    }
}

impl App for SettingsPanel {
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
            Pointer::Press { button: BTN_LEFT, x, y } => self.click(cx, x, y),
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
            "reload" if self.ov.is_open() => {
                // Pins changed from the dock or the launcher while open.
                let s = Settings::load();
                if s != self.v.settings {
                    self.v.settings = s;
                    self.v.sync_switches(true);
                    if let Some(id) = self.ov.id {
                        cx.mark(id);
                    }
                }
            }
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        self.ov.tick(cx);
        let running = self.v.fx.running();
        let switching = self.v.switches.iter().any(Anim::running);
        self.fx_running = !running.is_empty() || switching;
        if let Some(id) = self.ov.id.filter(|_| self.ov.is_open() && !self.ov.cpu_fade()) {
            let mut areas: Vec<R> = Vec::new();
            for h in running {
                areas.extend(self.v.hits.iter().filter(|(_, x)| *x == h).map(|(r, _)| *r));
            }
            for (i, a) in self.v.switches.iter().enumerate() {
                if a.running() {
                    let key = if i == 0 { Switch::Dock } else { Switch::Intellihide };
                    areas.extend(self.v.hits.iter().filter(|(_, x)| *x == Hit::Toggle(key)).map(|(r, _)| *r));
                }
            }
            for r in areas {
                cx.mark_area(id, lite_ui::geom::inflate(r, 2.0));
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
    i18n::load("lite-settings", include_str!("../i18n/en.json"));
    let start_open = bus::panel_command_line(bus::SETTINGS);
    app::run(bus::SETTINGS, |cx: &mut Cx<SettingsPanel>| {
        let mut p = SettingsPanel {
            ov: Overlay::new("lite-settings", "panel.settings_backdrop"),
            v: View {
                text: Text::new(),
                settings: Settings::load(),
                apps: Vec::new(),
                hits: Vec::new(),
                panel: None,
                fx: Fades::default(),
                switches: [Anim::new(0.0), Anim::new(0.0)],
                thumbs: Vec::new(),
            },
            fx_running: false,
        };
        if start_open {
            p.open(cx);
        }
        p
    });
}
