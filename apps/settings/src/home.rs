//! The Overview: the wallpaper melting into the page behind the computer's name, then
//! tiles with what is used most, each leading to its page.

use lite_core::theme::{accent, dim, fg};
use lite_ui::access::{self, Info, Role};
use lite_ui::button::{Button, ButtonKind};
use lite_ui::canvas::{clipped, fill_ring, fill_rrect};
use lite_ui::field::CONTROL_H;
use lite_ui::head::{Content, Kind};
use lite_ui::parts::{self, TILE_GAP, TILE_TITLED, TILE_X, TILE_Y};
use lite_ui::text::{baseline, FIGURE_SPACING};
use lite_ui::tiny_skia::{Color, Pixmap, PixmapPaint};
use lite_ui::widgets::{self, SWITCH_H, SWITCH_W};
use lite_ui::{chrome, data, i18n, icon, icons, theme, Canvas, Weight, R};

use crate::nav::Cat;
use crate::{Hit, Slider, Switch, View, SWITCHES};

const ROW: f32 = 50.0;
const FOOT: f32 = 10.0;
const FIGURE: f32 = 40.0;
/// The figure with its slider.
const LEVEL: f32 = FIGURE + 12.0 + 26.0;
/// From a theme's tile to the next row: its name under it.
pub const NAMED: f32 = 24.0;
pub const PICK_GAP: f32 = 12.0;
const RADIUS: f32 = 11.0;

/// What is at the end of a row.
#[derive(Clone, Copy)]
enum Trail {
    Go,
    Switch(Switch),
}

struct Line {
    icon: &'static str,
    title: String,
    small: String,
    hit: Hit,
    trail: Trail,
}

#[derive(Clone, Copy, PartialEq)]
enum Tile {
    Net,
    Sound,
    Screen,
    Look,
    Assistant,
    Updates,
    Sync,
}

/// The colors of a theme's small window: its ground, its cards, its accent.
pub type Swatch = [Color; 3];

pub fn swatch(id: &str) -> Option<Swatch> {
    let t = theme::preview(id)?;
    Some([t.color("palette.panel"), t.color("palette.soft"), t.color("palette.accent")])
}

/// Choices `least` wide or more over `inner`: how many in a row, and how wide each.
pub fn picks(inner: f32, least: f32) -> (usize, f32) {
    let n = (((inner + PICK_GAP) / (least + PICK_GAP)).floor() as usize).max(2);
    (n, ((inner - (n - 1) as f32 * PICK_GAP) / n as f32).floor())
}

impl View {
    /// The name of this computer: the one chosen for sync, or its own.
    fn computer(&self) -> String {
        Some(self.sync.st.name.trim()).filter(|n| self.sync.on && !n.is_empty()).map_or_else(|| self.host.clone(), str::to_string)
    }

    /// Lays the head out and gives its picture, once it is made; the window's tint comes
    /// with it.
    pub fn head_picture(&mut self, w: f32, scale: f32) -> Option<std::rc::Rc<lite_ui::backdrop::Backdrop>> {
        let name = self.computer();
        let least = if w <= chrome::NARROW { 180.0 } else { 236.0 };
        self.head.layout(&self.text, w, &Content { kind: Kind::Full, eyebrow: i18n::t("lite.images.local"), title: &name, sub: &self.machine.hardware, min_height: least, ..Content::default() });
        let k = self.settings.wallpaper;
        let spec = self.head.spec(scale);
        self.backs.as_mut()?.head(0, &format!("wallpaper-{k}"), &spec, || {
            Box::new(move || {
                let mut p = Pixmap::new(960, 540)?;
                lite_core::wallpaper::paint(&mut p, k, false);
                Some(p)
            })
        })
    }

    fn net_lines(&self) -> Vec<Line> {
        let mut v = Vec::new();
        let page = Hit::Open(Cat::Network);
        if let Some(s) = self.machine.wifi.as_ref() {
            let off = || i18n::t(if s.enabled { "net.notConnected" } else { "settings.manifest.off" }).to_string();
            if s.present {
                let c = s.connection.as_ref();
                let (title, small) = match c {
                    Some(c) => (c.ssid.clone(), [Some(format!("{}%", c.strength)), c.band.map(str::to_string)].into_iter().flatten().collect::<Vec<_>>().join(" · ")),
                    None => (i18n::t("net.wifi").to_string(), off()),
                };
                let icon = lite_core::status::wifi_icon(c.map(|c| c.strength as f32 / 100.0));
                v.push(Line { icon, title, small, hit: page, trail: if s.available { Trail::Switch(Switch::Wifi) } else { Trail::Go } });
            }
            if s.wired.iter().any(|i| i.up) || !s.present {
                let on = s.wired.iter().any(|i| i.up);
                v.push(Line { icon: "hud/ethernet", title: i18n::t("net.ethernet").into(), small: i18n::t(if on { "bt.connected" } else { "net.notConnected" }).into(), hit: page, trail: Trail::Go });
            }
        }
        if let Some(b) = self.machine.bt.as_ref().filter(|b| b.present) {
            let (title, small) = match b.connected() {
                Some(d) => (d.name.clone(), i18n::t("bt.connected").to_string()),
                None => (i18n::t("hud.bluetooth").to_string(), i18n::t(if b.powered { "net.notConnected" } else { "settings.manifest.off" }).to_string()),
            };
            v.push(Line { icon: if b.powered { "hud/bluetooth" } else { "hud/bluetooth-off" }, title, small, hit: page, trail: Trail::Switch(Switch::Bluetooth) });
        }
        if let Some(s) = self.ts.status.as_ref().filter(|s| s.installed) {
            let small = if s.signed_in { s.machine.clone().or(s.tailnet.clone()).unwrap_or_default() } else { i18n::t("net.notConnected").to_string() };
            v.push(Line { icon: "ui/globe", title: "Tailscale".into(), small, hit: Hit::Open(Cat::Network), trail: if self.ts.switchable() { Trail::Switch(Switch::Tailscale) } else { Trail::Go } });
        }
        v
    }

    fn screen_lines(&self) -> Vec<Line> {
        let mut v: Vec<Line> = Vec::new();
        if self.rd.backlight.is_none() {
            // No light to set: which screens there are.
            v.extend(self.disp.screens.iter().take(2).map(|s| Line {
                icon: "ui/monitor",
                title: s.title(),
                small: s.mode.map_or_else(|| i18n::t("settings.manifest.off").to_string(), |m| format!("{} × {}", m.width, m.height)),
                hit: Hit::Open(Cat::Display),
                trail: Trail::Go,
            }));
        }
        v.push(Line { icon: "ui/lock", title: i18n::t("settings.lock.title").into(), small: crate::lock::minutes(self.settings.lock_after), hit: Hit::Section(Cat::Display, "settings.lock.after"), trail: Trail::Go });
        v
    }

    fn assistant_lines(&self) -> Vec<Line> {
        let (model, who) = self.ai_now.clone();
        vec![
            Line { icon: "ui/message-circle", title: model, small: who, hit: Hit::Open(Cat::Assistant), trail: Trail::Go },
            Line { icon: "ui/mic", title: i18n::t("settings.section.voice").into(), small: self.vc_summary.clone(), hit: Hit::Open(Cat::Voice), trail: Trail::Go },
        ]
    }

    /// The outputs that fit on a line, and where.
    fn output_chips(&self, w: f32) -> Vec<(usize, f32, f32)> {
        let (mut x, mut v) = (0.0, Vec::new());
        for (i, n) in self.machine.sound.iter().flat_map(|s| &s.sinks).enumerate() {
            let cw = data::chip_width(&self.text, &n.label, false, false).min(w);
            if x + cw > w {
                break;
            }
            v.push((i, x, cw));
            x += cw + 6.0;
        }
        v
    }

    fn tile_height(&self, t: Tile, w: f32) -> f32 {
        let lines = |n: usize| TILE_TITLED - 4.0 + n as f32 * ROW + FOOT;
        match t {
            Tile::Net => lines(self.net_lines().len()),
            Tile::Sound if self.rd.volume.is_none() => TILE_TITLED + 40.0,
            Tile::Sound => TILE_TITLED + LEVEL + if self.output_chips(w - 2.0 * TILE_X).is_empty() { FOOT } else { 10.0 + data::CHIP_H + TILE_Y },
            Tile::Screen => lines(self.screen_lines().len()) + if self.rd.backlight.is_some() { LEVEL + 6.0 } else { 0.0 },
            Tile::Look => TILE_TITLED + (self.look_picks(w).1 * 0.56).round() + NAMED + FOOT,
            Tile::Assistant => lines(2),
            Tile::Updates | Tile::Sync => ROW + 2.0 * FOOT,
        }
    }

    fn look_picks(&self, w: f32) -> (usize, f32) {
        picks(w - 2.0 * TILE_X, 96.0)
    }

    /// The page from `start` (where its top is); returns where it ends.
    pub fn paint_home(&mut self, cv: &mut Canvas, w: f32, start: f32) -> f32 {
        let made = self.head_picture(w, cv.scale());
        let head = std::mem::take(&mut self.head);
        head.paint(cv, &mut self.text, start, made.as_deref(), |_| 0.0);
        let mut y = start + head.h + 4.0;
        self.head = head;
        let pad = parts::page_pad(w);
        let inner = w - 2.0 * pad;
        let mut tiles = vec![Tile::Net, Tile::Sound, Tile::Screen, Tile::Look, Tile::Assistant, Tile::Updates];
        if self.sync.installed {
            tiles.push(Tile::Sync);
        }
        // Three in a row, then two; two in every row; one.
        let per: &[usize] = if inner >= 760.0 { &[3, 2, 2] } else if inner >= 540.0 { &[2] } else { &[1] };
        let mut rest = &tiles[..];
        let mut k = 0;
        while !rest.is_empty() {
            let n = per[k.min(per.len() - 1)].min(rest.len());
            k += 1;
            let (row, more) = rest.split_at(n);
            rest = more;
            let tw = (inner - (n - 1) as f32 * TILE_GAP) / n as f32;
            let h = row.iter().map(|t| self.tile_height(*t, tw)).fold(0.0, f32::max).round();
            for (i, t) in row.iter().enumerate() {
                let x0 = (pad + i as f32 * (tw + TILE_GAP)).round();
                let r = (x0, y, (pad + i as f32 * (tw + TILE_GAP) + tw).round() - x0, h);
                self.paint_tile(cv, *t, r);
            }
            y += h + TILE_GAP;
        }
        y - TILE_GAP
    }

    fn paint_tile(&mut self, cv: &mut Canvas, t: Tile, r: R) {
        parts::tile(cv, r);
        let (x, w) = (r.0 + TILE_X, r.2 - 2.0 * TILE_X);
        let body = r.1 + TILE_TITLED;
        let list = body - 4.0;
        match t {
            Tile::Net => {
                self.tile_head(cv, r, "ui/network", "hud.network", Cat::Network);
                let v = self.net_lines();
                self.lines_at(cv, r, list, v);
            }
            Tile::Sound => {
                let icon = if self.rd.volume.is_some_and(|v| v.1) { "hud/volume-muted" } else { "ui/volume" };
                self.tile_head(cv, r, icon, "hud.sound", Cat::Sound);
                let Some((v, _)) = self.rd.volume else {
                    let line = i18n::t("lite.settings.no_mixer");
                    self.text.draw_fit(cv, line, x, body + 14.0, 12.5, Weight::Regular, dim(), w);
                    return;
                };
                self.level(cv, x, body, w, v, Slider::Volume, "touchbar.volume");
                let sinks: Vec<(String, bool)> = self.machine.sound.iter().flat_map(|s| &s.sinks).map(|n| (n.label.clone(), n.default)).collect();
                for (i, cx, cw) in self.output_chips(w) {
                    let c = (x + cx, body + LEVEL + 10.0, cw, data::CHIP_H);
                    data::chip(cv, &mut self.text, c, &sinks[i].0, None, sinks[i].1 || sinks.len() == 1, self.fx.get(Hit::Output(i)), None);
                    self.body_hits.push((c, Hit::Output(i)));
                }
            }
            Tile::Screen => {
                self.tile_head(cv, r, "ui/monitor", "common.display", Cat::Display);
                let mut y = list;
                if self.rd.backlight.is_some() {
                    self.level(cv, x, body, w, self.rd.brightness, Slider::Brightness, "settings.power.screenBrightness");
                    y += LEVEL + 6.0;
                }
                let v = self.screen_lines();
                self.lines_at(cv, r, y, v);
            }
            Tile::Look => {
                self.tile_head(cv, r, "ui/palette", "settings.section.appearance", Cat::Appearance);
                let (n, tw) = self.look_picks(r.2);
                // The theme in use is always one of them.
                let base = theme::current().base.clone();
                let mut ids: Vec<usize> = (0..self.rd.themes.len().min(n)).collect();
                if let Some(at) = self.rd.themes.iter().position(|t| t.id == base).filter(|at| *at >= n) {
                    ids[n - 1] = at;
                }
                for (k, i) in ids.into_iter().enumerate() {
                    self.theme_pick(cv, i, (x + k as f32 * (tw + PICK_GAP), body, tw, (tw * 0.56).round()));
                }
            }
            Tile::Assistant => {
                self.tile_title(cv, r, "ui/brain", i18n::t("settings.section.assistant"));
                let c = (r.0 + r.2 - TILE_X - SWITCH_W, r.1 + 15.0, SWITCH_W, SWITCH_H);
                self.switch_at(cv, c, Switch::Ai, i18n::t("settings.section.assistant"));
                let v = self.assistant_lines();
                self.lines_at(cv, r, list, v);
            }
            Tile::Updates => {
                let n = self.updates;
                let title = if n == 0 { i18n::t("store.upToDate").to_string() } else { i18n::tp("store.updatesCount", n as i64, &[("count", &n.to_string())]) };
                let line = Line { icon: "ui/download", title, small: i18n::t("lite.settings.updates_check").into(), hit: Hit::UpdatesCheck, trail: Trail::Go };
                let y = r.1 + (r.3 - ROW) / 2.0;
                if n == 0 {
                    return self.line(cv, r, y, &line);
                }
                let b = Button::new(i18n::t("store.notify.update"), ButtonKind::Primary);
                let bw = b.width(&self.text);
                let br = (r.0 + r.2 - TILE_X - bw, r.1 + (r.3 - CONTROL_H) / 2.0, bw, CONTROL_H);
                b.paint(cv, &mut self.text, br, self.fx.get(Hit::UpdatesCheck));
                self.body_hits.push((br, Hit::UpdatesCheck));
                self.line_words(cv, r, y, &line, bw + 12.0);
            }
            Tile::Sync => {
                let line = Line { icon: "ui/refresh", title: i18n::t("lite.settings.section.sync").into(), small: self.sync.in_a_line(), hit: Hit::Open(Cat::Sync), trail: Trail::Go };
                self.line(cv, r, r.1 + (r.3 - ROW) / 2.0, &line);
            }
        }
    }

    /// The icon and the title of a tile.
    pub fn tile_title(&mut self, cv: &mut Canvas, r: R, name: &str, title: &str) {
        icon::draw(cv, name, r.0 + TILE_X + 9.0, r.1 + TILE_Y + 11.0, 20.0, accent());
        self.text.draw_fit(cv, title, r.0 + TILE_X + 29.0, baseline(r.1 + TILE_Y, 21.75, 15.0), 15.0, Weight::Bold, fg(), r.2 - 2.0 * TILE_X - 29.0 - 24.0);
    }

    /// ... that leads to its page.
    fn tile_head(&mut self, cv: &mut Canvas, r: R, name: &str, key: &'static str, cat: Cat) {
        let hit = Hit::Open(cat);
        let top = (r.0 + 8.0, r.1 + 7.0, r.2 - 16.0, 38.0);
        data::row_hover(cv, top, self.fx.get(hit));
        access::add(cv, top, || Info::button(i18n::t(key)));
        self.tile_title(cv, r, name, i18n::t(key));
        icons::chevron_right(cv, r.0 + r.2 - TILE_X - 6.0, r.1 + TILE_Y + 11.0, 16.0, accent());
        self.body_hits.push((top, hit));
    }

    fn lines_at(&mut self, cv: &mut Canvas, r: R, mut y: f32, v: Vec<Line>) {
        for l in &v {
            self.line(cv, r, y, l);
            y += ROW;
        }
    }

    fn line(&mut self, cv: &mut Canvas, r: R, y: f32, l: &Line) {
        // The switch takes the pointer before the row under it.
        if let Trail::Switch(s) = l.trail {
            let c = (r.0 + r.2 - TILE_X - SWITCH_W, y + (ROW - SWITCH_H) / 2.0, SWITCH_W, SWITCH_H);
            self.switch_hit(c, s);
        }
        let row = (r.0 + 8.0, y + 1.0, r.2 - 16.0, ROW - 2.0);
        self.body_hits.push((row, l.hit));
        if !cv.visible(row.0, row.1, row.2, row.3) {
            return;
        }
        data::row_hover(cv, row, self.fx.get(l.hit));
        self.line_words(cv, r, y, l, if matches!(l.trail, Trail::Switch(_)) { SWITCH_W + 12.0 } else { 26.0 });
        match l.trail {
            Trail::Go => icons::chevron_right(cv, r.0 + r.2 - TILE_X - 6.0, y + ROW / 2.0, 16.0, dim()),
            Trail::Switch(s) => {
                let c = (r.0 + r.2 - TILE_X - SWITCH_W, y + (ROW - SWITCH_H) / 2.0, SWITCH_W, SWITCH_H);
                self.switch_paint(cv, c, s, &l.title);
            }
        }
    }

    fn line_words(&mut self, cv: &mut Canvas, r: R, y: f32, l: &Line, room: f32) {
        icon::draw(cv, l.icon, r.0 + TILE_X + 9.0, y + ROW / 2.0, 20.0, fg());
        let row = (r.0, y, r.2, ROW);
        parts::row_text(cv, &mut self.text, row, r.0 + TILE_X + 32.0, r.2 - 2.0 * TILE_X - 32.0 - room, &l.title, &l.small, false);
    }

    fn switch_hit(&mut self, r: R, s: Switch) {
        self.body_hits.push(((r.0 - 8.0, r.1 - 8.0, r.2 + 16.0, r.3 + 16.0), Hit::Toggle(s)));
    }

    fn switch_paint(&mut self, cv: &mut Canvas, r: R, s: Switch, name: &str) {
        let on = self.switch_on(s);
        access::add(cv, r, || Info::new(Role::Switch, name).on(on));
        let _q = access::quiet(cv);
        let i = SWITCHES.iter().position(|k| *k == s).unwrap_or(0);
        widgets::switch(cv, r.0, r.1, self.switches[i].value());
    }

    pub fn switch_at(&mut self, cv: &mut Canvas, r: R, s: Switch, name: &str) {
        self.switch_hit(r, s);
        self.switch_paint(cv, r, s, name);
    }

    /// A large light figure over its slider.
    #[allow(clippy::too_many_arguments)]
    fn level(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32, value: f32, s: Slider, key: &str) {
        let v = match self.drag {
            Some((d, v)) if d == s => v,
            _ => value,
        };
        let at = baseline(y, FIGURE, FIGURE);
        let end = self.text.draw_spaced(cv, &format!("{}", (v * 100.0).round() as i32), x, at, FIGURE, Weight::Light, FIGURE_SPACING, fg());
        self.text.draw(cv, "%", end + 2.0, at, 16.0, Weight::Light, dim());
        let cy = y + FIGURE + 12.0 + 13.0;
        access::add(cv, (x, cy - 13.0, w, 26.0), || Info::new(Role::Slider, i18n::t(key)).value(v));
        let _q = access::quiet(cv);
        widgets::slider(cv, x, x + w, cy, v, true);
        self.tracks[s as usize] = (x, x + w);
        self.body_hits.push(((x - 10.0, cy - 13.0, w + 20.0, 26.0), Hit::Slider(s)));
    }

    // ---------- pictures to choose from ----------

    /// Wallpaper `k` as large as `r`, with its corners cut.
    pub fn paper_at(&mut self, cv: &mut Canvas, k: usize, r: R) {
        let s = cv.scale();
        let (w, h) = ((r.2 * s).round() as u32, (r.3 * s).round() as u32);
        if !self.small.iter().any(|p| p.0 == (k, w, h)) {
            let Some(p) = self.machine.paper(k).and_then(|p| lite_ui::backdrop::cover(p, w, h)) else {
                return fill_rrect(cv, r.0, r.1, r.2, r.3, theme::current().round(RADIUS), lite_core::theme::c("panel.tile"));
            };
            let mut p = p;
            lite_ui::canvas::round_corners(&mut p, theme::current().round(RADIUS) * s);
            // Only the sizes on screen are kept.
            if self.small.len() >= 16 {
                self.small.clear();
            }
            self.small.push(((k, w, h), p));
        }
        if let Some((_, p)) = self.small.iter().find(|p| p.0 == (k, w, h)) {
            cv.draw_device_pixmap(r.0, r.1, p.as_ref(), &PixmapPaint::default());
        }
    }

    /// Theme `i` as a small window over the wallpaper, with its name.
    pub fn theme_pick(&mut self, cv: &mut Canvas, i: usize, r: R) {
        let Some((id, name)) = self.rd.themes.get(i).map(|t| (t.id.clone(), t.name.clone())) else { return };
        let hit = Hit::Theme(i);
        self.body_hits.push(((r.0, r.1, r.2, r.3 + NAMED - 4.0), hit));
        if !cv.visible(r.0 - 5.0, r.1 - 5.0, r.2 + 10.0, r.3 + NAMED + 5.0) {
            return;
        }
        let chosen = theme::current().base == id;
        access::add(cv, r, || Info::button(&name).on(chosen));
        let _q = access::quiet(cv);
        self.paper_at(cv, self.settings.wallpaper, r);
        if let Some(Some([ground, card, accent])) = self.rd.swatches.get(i).copied() {
            clipped(cv, r, |cv| {
                let (x, y, w) = ((r.0 + r.2 * 0.16).round(), (r.1 + r.3 * 0.2).round(), (r.2 * 0.68).round());
                let inside = |cv: &mut Canvas| {
                    fill_rrect(cv, x, y, w, r.3 + 10.0, 7.0, ground);
                    fill_rrect(cv, x + 8.0, y + 8.0, w * 0.3, 5.0, 2.5, accent);
                    fill_rrect(cv, x + 8.0, y + 20.0, w - 16.0, r.3, 5.0, card);
                };
                inside(cv);
            });
        }
        self.pick_frame(cv, r, hit, chosen);
        self.pick_name(cv, r, &name, chosen);
    }

    /// The ring around what is chosen, or pointed at.
    pub fn pick_frame(&mut self, cv: &mut Canvas, r: R, hit: Hit, chosen: bool) {
        let hv = self.fx.get(hit);
        let color = if chosen {
            accent()
        } else if hv > 0.004 {
            lite_ui::color::fade(lite_core::theme::c("panel.ring_hover"), hv)
        } else {
            return;
        };
        let rad = theme::current().round(RADIUS);
        fill_ring(cv, (r.0 - 4.0, r.1 - 4.0, r.2 + 8.0, r.3 + 8.0, rad + 4.0), (r.0 - 2.0, r.1 - 2.0, r.2 + 4.0, r.3 + 4.0, rad + 2.0), color);
    }

    pub fn pick_name(&mut self, cv: &mut Canvas, r: R, name: &str, chosen: bool) {
        let (weight, ink) = if chosen { (Weight::Medium, fg()) } else { (Weight::Regular, dim()) };
        self.text.draw_fit(cv, name, r.0, r.1 + r.3 + 18.0, 12.0, weight, ink, r.2);
    }
}
