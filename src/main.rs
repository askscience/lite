//! aura-lite: a small shell for sway on machines without a usable GPU.
//!
//! wlr-layer-shell surfaces drawn on the CPU (tiny-skia into wl_shm buffers):
//! - the background;
//! - the top bar: launcher button, clock, date, status button (Wi-Fi, volume,
//!   battery) and power button;
//! - the dock: pinned and running apps; with intellihide it steps aside while a
//!   window covers it and comes back when the pointer touches the bottom edge;
//! - one full-screen overlay that shows, one at a time, the app launcher, the quick
//!   panel, the power menu or the settings. A click outside the panel or Esc closes it.
//!
//! `aura-lite` runs the shell; `aura-lite toggle|quick|power|settings` opens or closes
//! that view of the running shell.

mod apps;
mod settings;
mod sway;
mod system;

use std::os::unix::net::UnixDatagram;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use chrono::{Datelike, Local, Timelike};
use aura_ui::anim::{self, Anim, Ease, Fades};
use aura_ui::canvas::{fill_circle, fill_rect, fill_rrect, paint as solid};
use aura_ui::tiny_skia::{
    Color, GradientStop, LinearGradient, PathBuilder, Pixmap, PixmapPaint, Point, RadialGradient, SpreadMode, Stroke,
    Transform,
};
use aura_ui::{icons, inside, keys, overlaps, rgba, widgets, Canvas, Keymap, Surface, Text, Weight, R};
use rustix::event::{poll, PollFd, PollFlags};
use wayland_client::{
    delegate_noop,
    globals::{registry_queue_init, GlobalListContents},
    protocol::{
        wl_compositor::WlCompositor,
        wl_keyboard::{self, WlKeyboard},
        wl_pointer::{self, WlPointer},
        wl_registry::WlRegistry,
        wl_seat::{self, WlSeat},
        wl_shm::WlShm,
        wl_surface::WlSurface,
    },
    Connection, Dispatch, QueueHandle, WEnum,
};
use wayland_protocols::wp::cursor_shape::v1::client::{
    wp_cursor_shape_device_v1::{self, WpCursorShapeDeviceV1},
    wp_cursor_shape_manager_v1::WpCursorShapeManagerV1,
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{self, Anchor, KeyboardInteractivity, ZwlrLayerSurfaceV1},
};

use settings::{Settings, DOCK_SIZES};

const BAR_H: u32 = 30;
const TILE_W: f32 = 112.0;
const TILE_H: f32 = 108.0;
const PANEL_BG: (u8, u8, u8) = (26, 29, 39);
const ACCENT: (u8, u8, u8) = (111, 168, 255);
/// Space around the dock body inside its surface (shadow).
const DOCK_PAD: f32 = 8.0;
const DOCK_MARGIN: i32 = 6;
const DOCK_HIDE_DELAY: Duration = Duration::from_millis(700);

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;

fn fg() -> Color {
    rgba(232, 235, 242, 1.0)
}
fn dim() -> Color {
    rgba(160, 167, 182, 1.0)
}
fn panel_bg() -> Color {
    rgba(PANEL_BG.0, PANEL_BG.1, PANEL_BG.2, 1.0)
}
fn accent() -> Color {
    rgba(ACCENT.0, ACCENT.1, ACCENT.2, 1.0)
}

/// Background presets: three gradient stops and two soft lights.
type Rgb = (u8, u8, u8);
const WALLPAPERS: [([Rgb; 3], (Rgb, f32), (Rgb, f32)); 3] = [
    ([(15, 26, 42), (24, 33, 62), (44, 28, 64)], ((56, 170, 190), 0.22), ((150, 90, 220), 0.18)),
    ([(40, 22, 46), (110, 48, 70), (206, 112, 84)], ((255, 190, 120), 0.22), ((110, 60, 160), 0.20)),
    ([(10, 30, 28), (18, 50, 46), (38, 70, 56)], ((120, 200, 150), 0.20), ((30, 120, 140), 0.18)),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Background,
    Bar,
    Dock,
    Overlay,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Mode {
    Launcher,
    Quick,
    Power,
    Settings,
    /// Not an overlay view: the bar button that shows or hides aura-chat.
    Chat,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum PowerItem {
    Lock,
    Suspend,
    Logout,
    Reboot,
    Poweroff,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Slider {
    Brightness,
    Volume,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum SetKey {
    Dock,
    Intellihide,
}

/// What a point of the overlay does when clicked.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Hit {
    Tile(usize),
    Slider(Slider),
    Mute,
    Item(PowerItem),
    OpenSettings,
    Close,
    Toggle(SetKey),
    Size(usize),
    Wallpaper(usize),
    Pin(usize),
}

struct Surf {
    ui: Surface,
    layer: ZwlrLayerSurfaceV1,
    configured: bool,
}

impl std::ops::Deref for Surf {
    type Target = Surface;
    fn deref(&self) -> &Surface {
        &self.ui
    }
}

impl Surf {
    fn destroy(self) {
        self.layer.destroy();
        self.ui.destroy();
    }
}

/// One dock slot: a pinned app and/or the windows of an app.
#[derive(PartialEq)]
struct DockItem {
    app: Option<usize>,
    app_id: String,
    pinned: bool,
    windows: Vec<i64>,
    focused: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct DockGeom {
    w: u32,
    h: u32,
    shown: bool,
    exclusive: i32,
}

#[derive(Clone, Copy, PartialEq)]
enum Lang {
    It,
    En,
}

impl Lang {
    fn from_env() -> Lang {
        let l = std::env::var("LC_ALL")
            .ok()
            .filter(|v| !v.is_empty())
            .or_else(|| std::env::var("LANG").ok())
            .unwrap_or_default();
        if l.starts_with("en") { Lang::En } else { Lang::It }
    }
    fn code(self) -> &'static str {
        match self {
            Lang::It => "it",
            Lang::En => "en",
        }
    }
    fn t(self, key: &str) -> &'static str {
        let it = self == Lang::It;
        match key {
            "search" => if it { "Cerca un'app" } else { "Search apps" },
            "nothing" => if it { "Nessuna app trovata" } else { "No apps found" },
            "wifi" => "Wi-Fi",
            "offline" => if it { "Non connesso" } else { "Not connected" },
            "battery" => if it { "Batteria" } else { "Battery" },
            "charging" => if it { "in carica" } else { "charging" },
            "lock" => if it { "Blocca" } else { "Lock" },
            "suspend" => if it { "Sospendi" } else { "Suspend" },
            "logout" => if it { "Esci dalla sessione" } else { "Log out" },
            "reboot" => if it { "Riavvia" } else { "Restart" },
            "poweroff" => if it { "Spegni" } else { "Shut down" },
            "settings" => if it { "Impostazioni" } else { "Settings" },
            "dock" => "Dock",
            "show_dock" => if it { "Mostra la dock" } else { "Show the dock" },
            "intellihide" => if it { "Nascondi quando una finestra la copre" } else { "Hide when a window covers it" },
            "icon_size" => if it { "Dimensione icone" } else { "Icon size" },
            "small" => if it { "Piccole" } else { "Small" },
            "medium" => if it { "Medie" } else { "Medium" },
            "large" => if it { "Grandi" } else { "Large" },
            "background" => if it { "Sfondo" } else { "Background" },
            "wp0" => if it { "Notte" } else { "Night" },
            "wp1" => if it { "Alba" } else { "Dawn" },
            "wp2" => if it { "Bosco" } else { "Forest" },
            "dock_apps" => if it { "App nella dock" } else { "Apps in the dock" },
            _ => "",
        }
    }
    fn date(self, d: &chrono::DateTime<Local>) -> String {
        const IT_D: [&str; 7] = ["lun", "mar", "mer", "gio", "ven", "sab", "dom"];
        const IT_M: [&str; 12] = ["gen", "feb", "mar", "apr", "mag", "giu", "lug", "ago", "set", "ott", "nov", "dic"];
        const EN_D: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
        const EN_M: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
        let wd = d.weekday().num_days_from_monday() as usize;
        let m = d.month0() as usize;
        match self {
            Lang::It => format!("{} {} {}", IT_D[wd], d.day(), IT_M[m]),
            Lang::En => format!("{} {} {}", EN_D[wd], EN_M[m], d.day()),
        }
    }
}

struct State {
    qh: QueueHandle<State>,
    compositor: WlCompositor,
    shm: WlShm,
    layer_shell: ZwlrLayerShellV1,
    cursor_mgr: Option<WpCursorShapeManagerV1>,
    alpha_mgr: Option<aura_ui::surface::AlphaManager>,
    cursor_dev: Option<WpCursorShapeDeviceV1>,
    pointer: Option<WlPointer>,
    keyboard: Option<WlKeyboard>,

    bg: Option<Surf>,
    bar: Option<Surf>,
    dock: Option<Surf>,
    overlay: Option<Surf>,
    mode: Mode,

    pointer_on: Option<Kind>,
    px: f32,
    py: f32,
    bar_btns: Vec<(R, Mode)>,
    bar_hover: Option<Mode>,

    text: Text,
    lang: Lang,
    settings: Settings,

    // Launcher and dock share the app list.
    apps: Vec<apps::App>,
    query: String,
    selected: usize,
    search_rect: R,

    // Overlay hit areas of the last frame, and the panel itself (clicks outside close).
    hits: Vec<(R, Hit)>,
    panel_rect: Option<R>,
    hover: Option<Hit>,
    tracks: Vec<(Slider, f32, f32)>,
    drag: Option<Slider>,
    last_volume_set: Instant,

    // Dock.
    ipc: Option<sway::Ipc>,
    windows: Vec<sway::Win>,
    dock_items: Vec<DockItem>,
    dock_hits: Vec<(R, usize)>,
    dock_hover: Option<usize>,
    dock_geom: Option<DockGeom>,
    pointer_in_dock: bool,
    dock_hide_at: Option<Instant>,

    // Animations.
    /// Overlay presence: 0 hidden, 1 shown; it fades and slides in and out.
    ov_anim: Anim,
    ov_closing: bool,
    /// The overlay surface while hidden, kept for the next opening.
    ov_idle: Option<Surf>,
    /// The compositor fades the overlay (alpha-modifier): no redraw while it fades.
    ov_alpha: bool,
    /// The overlay content (without backdrop) while it animates, and the area it covers.
    ov_cache: Option<(Pixmap, R)>,
    ov_fx: Fades<Hit>,
    sel_fx: Fades<usize>,
    bar_fx: Fades<Mode>,
    dock_fx: Fades<usize>,
    switches: [Anim; 2],
    /// Dock position: 0 shown, 1 hidden below the screen edge.
    dock_slide: Anim,
    dock_up: bool,
    dock_margin: i32,
    bar_fx_running: bool,
    dock_fx_running: bool,
    ov_fx_running: bool,

    // Caches.
    wall: Option<(usize, Pixmap)>,
    thumbs: Vec<Pixmap>,
    keymap: Keymap,
    wifi: Option<(String, f32)>,
    bat: Option<(u32, bool)>,

    // Machine state.
    backlight: Option<system::Backlight>,
    /// Brightness as last read or set: reading it can be an ACPI call of tens of ms.
    bright: f32,
    volume: Option<(f32, bool)>,
    wifi_ssid: Option<String>,
    minute: u32,
}

/// Battery level and whether it is charging, when a battery is in use.
fn battery() -> Option<(u32, bool)> {
    let read = |p: &std::path::Path, f: &str| std::fs::read_to_string(p.join(f)).unwrap_or_default().trim().to_string();
    let supplies: Vec<_> = std::fs::read_dir("/sys/class/power_supply").ok()?.flatten().map(|e| e.path()).collect();
    // On mains power a pack that says it is discharging is a dead one misreported
    // by the firmware: nothing worth showing.
    let on_mains = supplies.iter().any(|p| read(p, "type") == "Mains" && read(p, "online") == "1");
    for p in supplies {
        if read(&p, "type") != "Battery" {
            continue;
        }
        let cap: u32 = read(&p, "capacity").parse().ok()?;
        return match read(&p, "status").as_str() {
            "Discharging" if !on_mains => Some((cap, false)),
            "Charging" => Some((cap, true)),
            _ => None, // full, not charging or a dead pack on AC: nothing worth showing
        };
    }
    None
}

fn wifi_level(q: f32) -> u32 {
    if q <= 0.0 {
        0
    } else if q < 0.4 {
        1
    } else if q < 0.7 {
        2
    } else {
        3
    }
}

/// A panel card.
fn card(pm: &mut Canvas, r: R) {
    widgets::card(pm, r, 16.0, panel_bg());
}

/// The rows and columns of `pm` that hold anything (alpha > 0), as a rectangle.
fn opaque_area(pm: &Pixmap) -> R {
    let (w, h) = (pm.width() as usize, pm.height() as usize);
    let px = pm.pixels();
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for y in 0..h {
        let row = &px[y * w..(y + 1) * w];
        let Some(a) = row.iter().position(|p| p.alpha() != 0) else { continue };
        let b = row.iter().rposition(|p| p.alpha() != 0).unwrap_or(a);
        x0 = x0.min(a);
        x1 = x1.max(b + 1);
        y0 = y0.min(y);
        y1 = y1.max(y + 1);
    }
    if x1 <= x0 {
        return (0.0, 0.0, 0.0, 0.0);
    }
    (x0 as f32, y0 as f32, (x1 - x0) as f32, (y1 - y0) as f32)
}

/// Draws an app icon at (x, y) with side `s`, or a colored tile with its initial.
fn app_icon(pm: &mut Canvas, text: &mut Text, app: Option<&apps::App>, name: &str, x: f32, y: f32, s: f32) {
    if !pm.visible(x, y, s, s) {
        return;
    }
    let icon = app.and_then(|a| a.icon_at(s.round() as u32));
    widgets::icon_tile(pm, text, icon.as_deref(), name, x, y, s.round(), 1.0);
}

impl State {
    fn surf(&mut self, k: Kind) -> &mut Option<Surf> {
        match k {
            Kind::Background => &mut self.bg,
            Kind::Bar => &mut self.bar,
            Kind::Dock => &mut self.dock,
            Kind::Overlay => &mut self.overlay,
        }
    }

    fn make(&self, kind: Kind) -> Surf {
        let wl = self.compositor.create_surface(&self.qh, ());
        let (layer, ns) = match kind {
            Kind::Background => (Layer::Background, "aura-background"),
            Kind::Bar => (Layer::Top, "aura-bar"),
            Kind::Dock => (Layer::Top, "aura-dock"),
            Kind::Overlay => (Layer::Overlay, "aura-overlay"),
        };
        let ls = self.layer_shell.get_layer_surface(&wl, None, layer, ns.into(), &self.qh, kind);
        match kind {
            Kind::Background => {
                ls.set_anchor(Anchor::all());
                ls.set_exclusive_zone(-1);
            }
            Kind::Bar => {
                ls.set_anchor(Anchor::Top | Anchor::Left | Anchor::Right);
                ls.set_size(0, BAR_H);
                ls.set_exclusive_zone(BAR_H as i32);
            }
            Kind::Dock => {
                ls.set_anchor(Anchor::Bottom);
                ls.set_size(100, 4);
            }
            Kind::Overlay => {
                ls.set_anchor(Anchor::all());
                ls.set_exclusive_zone(-1);
                ls.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
            }
        }
        wl.commit();
        Surf { ui: Surface::new(wl), layer: ls, configured: false }
    }

    /// Opens `mode`, switches to it, or closes it when it is already open.
    fn toggle(&mut self, mode: Mode) {
        if mode == Mode::Chat {
            self.close();
            chat_toggle();
            return;
        }
        if self.overlay.is_some() && self.mode == mode {
            self.close();
            return;
        }
        self.mode = mode;
        self.hover = None;
        self.drag = None;
        match mode {
            Mode::Launcher => {
                self.reload_apps();
                self.query.clear();
                self.selected = 0;
            }
            Mode::Quick => {
                self.read_status();
                self.bright = self.backlight.as_ref().map(|b| b.get()).unwrap_or(0.0);
                self.volume = system::volume();
                self.wifi_ssid = system::wifi_quality().and_then(|(iface, _)| system::wifi_ssid(&iface));
            }
            Mode::Settings => self.reload_apps(),
            Mode::Power | Mode::Chat => {}
        }
        if self.overlay.is_none() {
            let mut o = match self.ov_idle.take() {
                Some(o) => {
                    // Mapping again: an initial commit, then a configure.
                    o.ui.wl.commit();
                    o
                }
                None => self.make(Kind::Overlay),
            };
            let qh = self.qh.clone();
            self.ov_alpha = o.ui.enable_opacity(self.alpha_mgr.as_ref(), &qh);
            let _ = o.ui.set_opacity(0.0);
            self.overlay = Some(o);
            self.ov_anim.set(0.0);
        }
        // A view switch of an open overlay just redraws; opening (or reopening while
        // it fades out) fades in.
        self.ov_closing = false;
        self.ov_cache = None;
        self.ov_anim.to(1.0, anim::NORMAL, Ease::OutCubic);
        self.ov_fx.reset();
        self.sel_fx.reset();
        self.sel_fx.hover(Some(0));
        self.mark(Kind::Overlay);
        self.mark(Kind::Bar);
    }

    /// Starts closing the overlay: it fades out, then goes away (see `tick`).
    fn close(&mut self) {
        if self.overlay.is_none() || self.ov_closing {
            return;
        }
        self.ov_closing = true;
        self.ov_cache = None;
        self.ov_anim.to(0.0, anim::FAST, Ease::InCubic);
        self.drag = None;
        if !self.ov_alpha {
            self.mark(Kind::Overlay);
        }
        self.mark(Kind::Bar);
    }

    /// Takes the overlay off screen. The surface is kept for the next opening.
    fn destroy_overlay(&mut self) {
        if let Some(mut s) = self.overlay.take() {
            s.ui.unmap();
            s.configured = false;
            self.ov_idle = Some(s);
        }
        if self.pointer_on == Some(Kind::Overlay) {
            self.pointer_on = None;
        }
        self.ov_closing = false;
        self.ov_cache = None;
        self.drag = None;
        self.mark(Kind::Bar);
    }

    /// Whether the overlay is fading by being redrawn (no compositor alpha).
    fn cpu_fade(&self) -> bool {
        !self.ov_alpha && (self.ov_anim.running() || self.ov_closing)
    }

    /// Whether surface `k` has motion that needs the next display frame.
    fn animating(&self, k: Kind) -> bool {
        match k {
            Kind::Overlay => self.cpu_fade() || self.ov_fx_running || (self.ov_alpha && self.ov_anim.running()),
            Kind::Bar => self.bar_fx_running,
            Kind::Dock => self.dock_fx_running || self.dock_slide.running(),
            Kind::Background => false,
        }
    }

    /// Advances animations: marks what moved, ends closings, slides the dock.
    fn tick(&mut self) {
        // Overlay.
        if self.overlay.is_some() {
            if self.ov_anim.running() && self.ov_alpha {
                // Faded by the compositor: see the end of this function.
            } else if self.ov_anim.running() {
                self.mark(Kind::Overlay);
            } else if self.ov_closing {
                self.destroy_overlay();
            } else if self.ov_cache.take().is_some() {
                self.mark(Kind::Overlay); // first still frame: drawn directly
            } else if self.ov_alpha {
                // The fade ended between two frames: land exactly on full opacity.
                if let Some(o) = self.overlay.as_mut().filter(|o| o.configured && o.ui.shown() && !o.ui.frame_pending()) {
                    if o.ui.set_opacity(1.0) {
                        o.ui.wl.commit();
                    }
                }
            }
        }
        self.ov_fx_running = false;
        if self.overlay.is_some() && !self.cpu_fade() {
            let mut areas: Vec<R> = Vec::new();
            for h in self.ov_fx.running() {
                areas.extend(self.hits.iter().filter(|(_, x)| *x == h).map(|(r, _)| *r));
            }
            for n in self.sel_fx.running() {
                areas.extend(self.hits.iter().filter(|(_, x)| *x == Hit::Tile(n)).map(|(r, _)| *r));
            }
            for (i, a) in self.switches.iter().enumerate() {
                if a.running() {
                    let key = if i == 0 { SetKey::Dock } else { SetKey::Intellihide };
                    areas.extend(self.hits.iter().filter(|(_, x)| *x == Hit::Toggle(key)).map(|(r, _)| *r));
                }
            }
            self.ov_fx_running = !areas.is_empty();
            for r in areas {
                self.mark_area(Kind::Overlay, aura_ui::geom::inflate(r, 2.0));
            }
        }
        // Bar.
        let running = self.bar_fx.running();
        self.bar_fx_running = !running.is_empty();
        for m in running {
            if let Some(&(r, _)) = self.bar_btns.iter().find(|(_, x)| *x == m) {
                self.mark_area(Kind::Bar, r);
            }
        }
        // Dock.
        let running = self.dock_fx.running();
        self.dock_fx_running = !running.is_empty();
        for i in running {
            if let Some(&(r, _)) = self.dock_hits.iter().find(|(_, x)| *x == i) {
                self.mark_area(Kind::Dock, aura_ui::geom::inflate(r, 4.0));
            }
        }
        self.slide_dock();

        // The compositor fades the overlay already drawn. A frame that also repaints
        // carries the new opacity with it; otherwise commit just the opacity.
        if self.ov_alpha && self.ov_anim.running() {
            let (t, qh) = (self.ov_anim.value(), self.qh.clone());
            if let Some(o) = self.overlay.as_mut().filter(|o| o.configured && o.ui.shown() && !o.ui.frame_pending()) {
                if o.ui.set_opacity(t) && !o.ui.dirty() {
                    o.ui.commit_frame(&qh);
                }
            }
        }
    }

    /// Moves the dock to where its slide is, by its bottom margin: the compositor
    /// moves the picture, nothing is repainted.
    fn slide_dock(&mut self) {
        let Some(g) = self.dock_geom else { return };
        if !g.shown {
            return;
        }
        let m = -((g.h as f32) * self.dock_slide.value()).round() as i32;
        if !self.dock_slide.running() && !self.dock_up {
            // Slid away: become the thin strip that brings it back.
            self.update_dock();
            return;
        }
        if m != self.dock_margin {
            let qh = self.qh.clone();
            if let Some(d) = self.dock.as_mut() {
                d.layer.set_margin(0, 0, m, 0);
                // A dock still fully below the screen gets no frame callbacks, so a
                // pending one must not hold the slide back: commit the move alone.
                if d.ui.frame_pending() {
                    d.wl.commit();
                } else {
                    d.ui.commit_frame(&qh);
                }
                self.dock_margin = m;
            }
        }
    }

    /// Reads the installed apps again (new installs show up) and rebuilds the dock.
    fn reload_apps(&mut self) {
        self.apps = apps::load(self.lang.code());
        self.rebuild_dock();
    }

    fn filtered(&self) -> Vec<usize> {
        let q = self.query.trim().to_lowercase();
        (0..self.apps.len())
            .filter(|&i| q.is_empty() || self.apps[i].name.to_lowercase().contains(&q) || self.apps[i].exec.to_lowercase().contains(&q))
            .collect()
    }

    fn launch_selected(&mut self) {
        let list = self.filtered();
        if let Some(&i) = list.get(self.selected) {
            apps::launch(&self.apps[i]);
            self.close();
        }
    }

    fn mark(&mut self, k: Kind) {
        if let Some(s) = self.surf(k).as_mut() {
            s.ui.invalidate_all();
        }
    }

    /// Repaints only `r` of surface `k`.
    fn mark_area(&mut self, k: Kind, r: R) {
        if let Some(s) = self.surf(k).as_mut() {
            s.ui.invalidate(r);
        }
    }

    fn save_settings(&mut self) {
        self.settings.save();
        self.rebuild_dock();
        self.mark(Kind::Overlay);
    }

    // ---------- dock ----------

    fn refresh_windows(&mut self) {
        if let Some(ipc) = self.ipc.as_mut() {
            self.windows = ipc.windows();
        }
        self.rebuild_dock();
    }

    /// Pinned apps first (in the user's order), then running apps that are not pinned.
    fn rebuild_dock(&mut self) {
        let mut items: Vec<DockItem> = Vec::new();
        for id in &self.settings.pinned {
            let app = self.apps.iter().position(|a| &a.id == id);
            if app.is_none() && !self.apps.is_empty() {
                continue; // uninstalled since it was pinned
            }
            items.push(DockItem { app, app_id: id.clone(), pinned: true, windows: Vec::new(), focused: false });
        }
        for w in &self.windows {
            let owner = items.iter().position(|it| match it.app {
                Some(a) => self.apps[a].owns(&w.app_id),
                None => it.app_id == w.app_id,
            });
            let idx = match owner {
                Some(i) => i,
                None => {
                    let app = self.apps.iter().position(|a| a.owns(&w.app_id));
                    items.push(DockItem { app, app_id: w.app_id.clone(), pinned: false, windows: Vec::new(), focused: false });
                    items.len() - 1
                }
            };
            items[idx].windows.push(w.id);
            items[idx].focused |= w.focused;
        }
        // Sway reports every focus change and title update: repaint only when the
        // dock itself changes.
        let changed = items != self.dock_items;
        self.dock_items = items;
        self.update_dock();
        if changed {
            self.mark(Kind::Dock);
        }
    }

    fn icon_size(&self) -> f32 {
        DOCK_SIZES[self.settings.dock_size.min(2)]
    }

    /// Where the dock would be on screen, in output coordinates.
    fn dock_screen_rect(&self, w: u32, h: u32) -> R {
        let (sw, sh) = self.output_size();
        let x = (sw as f32 - w as f32) / 2.0;
        (x, sh as f32 - h as f32, w as f32, h as f32)
    }

    fn output_size(&self) -> (u32, u32) {
        match &self.bg {
            Some(s) if s.width() > 0 => s.size(),
            _ => (self.bar.as_ref().map(|b| b.width()).filter(|w| *w > 0).unwrap_or(1024), 600),
        }
    }

    /// Creates, sizes, shows or hides the dock to match settings, items and windows.
    fn update_dock(&mut self) {
        if !self.settings.dock || self.dock_items.is_empty() {
            if let Some(s) = self.dock.take() {
                s.destroy();
            }
            self.dock_geom = None;
            return;
        }
        let s = self.icon_size();
        let n = self.dock_items.len() as f32;
        let body_w = 12.0 + n * (s + 10.0) - 10.0 + 12.0;
        let body_h = s + 22.0;
        let w = (body_w + 2.0 * DOCK_PAD).ceil() as u32;
        // The gap under the dock belongs to the surface: the pointer resting on the
        // screen's bottom edge is still on the dock, so it does not hide and come back.
        let h = (body_h + 2.0 * DOCK_PAD + DOCK_MARGIN as f32).ceil() as u32;

        let covered = self.settings.intellihide && {
            let r = self.dock_screen_rect(w, h);
            self.windows.iter().any(|win| {
                win.visible
                    && (win.fullscreen
                        || overlaps(r, (win.rect.0 as f32, win.rect.1 as f32, win.rect.2 as f32, win.rect.3 as f32)))
            })
        };
        let holding = self.pointer_in_dock || self.dock_hide_at.is_some_and(|t| Instant::now() < t);
        let up = !covered || holding;
        let first = self.dock.is_none();
        if up != self.dock_up {
            self.dock_up = up;
            if up {
                self.dock_slide.to(0.0, anim::SLOW, Ease::OutCubic);
            } else {
                self.dock_slide.to(1.0, anim::NORMAL, Ease::InCubic);
            }
        }
        if first {
            self.dock_slide.set(if up { 0.0 } else { 1.0 });
        }
        let exclusive = if self.settings.intellihide { 0 } else { h as i32 };
        // While up or moving, the dock has its full size and slides by its margin.
        // Once away, it is a transparent strip along the whole bottom edge: touching
        // the edge anywhere brings it back.
        let full = up || self.dock_slide.running();
        let geom = if full {
            DockGeom { w, h, shown: true, exclusive }
        } else {
            DockGeom { w: self.output_size().0, h: 3, shown: false, exclusive }
        };

        if first {
            self.dock = Some(self.make(Kind::Dock));
            self.dock_geom = None;
        }
        if self.dock_geom != Some(geom) {
            let m = if geom.shown { -((h as f32) * self.dock_slide.value()).round() as i32 } else { 0 };
            let d = self.dock.as_ref().unwrap();
            d.layer.set_size(geom.w, geom.h);
            d.layer.set_exclusive_zone(geom.exclusive);
            d.layer.set_margin(0, 0, m, 0);
            d.wl.commit();
            self.dock_margin = m;
            self.dock_geom = Some(geom);
            self.mark(Kind::Dock);
        }
    }

    fn paint_dock(&mut self, pm: &mut Canvas) {
        self.dock_hits.clear();
        if !self.dock_geom.is_some_and(|g| g.shown) {
            return; // hidden: a transparent strip that reveals the dock on hover
        }
        let (w, h) = (pm.width() as f32, pm.height() as f32);
        let body = (DOCK_PAD, DOCK_PAD, w - 2.0 * DOCK_PAD, h - 2.0 * DOCK_PAD - DOCK_MARGIN as f32);
        for i in 1..=3 {
            let d = i as f32 * 2.0;
            fill_rrect(pm, body.0 - d, body.1 - d + 3.0, body.2 + 2.0 * d, body.3 + 2.0 * d, 20.0 + d, rgba(0, 0, 0, 0.08));
        }
        fill_rrect(pm, body.0 - 1.0, body.1 - 1.0, body.2 + 2.0, body.3 + 2.0, 21.0, rgba(255, 255, 255, 0.10));
        fill_rrect(pm, body.0, body.1, body.2, body.3, 20.0, rgba(20, 23, 32, 0.92));

        let s = self.icon_size();
        let mut x = body.0 + 12.0;
        let y = body.1 + 9.0;
        let mut separator_done = false;
        for (i, item) in self.dock_items.iter().enumerate() {
            if !item.pinned && !separator_done && i > 0 {
                fill_rect(pm, x - 6.0, y + 4.0, 1.0, s - 8.0, rgba(255, 255, 255, 0.14));
                separator_done = true;
            }
            let cell = (x - 5.0, y - 5.0, s + 10.0, s + 10.0);
            let hv = self.dock_fx.get(i);
            if item.focused {
                widgets::highlight(pm, cell, 12.0, 0.14, 1.0);
            } else {
                widgets::highlight(pm, cell, 12.0, 0.08, hv);
            }
            let app = item.app.map(|a| &self.apps[a]);
            let name = app.map(|a| a.name.clone()).unwrap_or_else(|| item.app_id.rsplit('.').next().unwrap_or("?").to_string());
            // The hovered icon rises a little.
            app_icon(pm, &mut self.text, app, &name, x, (y - 3.0 * hv).round(), s);
            if !item.windows.is_empty() {
                let dot = if item.focused { accent() } else { rgba(232, 235, 242, 0.7) };
                let n = item.windows.len().min(3);
                for k in 0..n {
                    let dx = (k as f32 - (n as f32 - 1.0) / 2.0) * 6.0;
                    fill_circle(pm, x + s / 2.0 + dx, y + s + 7.0, 2.0, dot);
                }
            }
            self.dock_hits.push((cell, i));
            x += s + 10.0;
        }
    }

    fn dock_click(&mut self, button: u32) {
        let Some(&(_, i)) = self.dock_hits.iter().find(|(r, _)| inside(*r, self.px, self.py)) else { return };
        let item = &self.dock_items[i];
        match button {
            BTN_RIGHT => {
                // Pin or unpin. A running app without a desktop entry cannot be pinned.
                if let Some(a) = item.app {
                    let id = self.apps[a].id.clone();
                    self.settings.toggle_pin(&id);
                    self.save_settings();
                }
            }
            BTN_MIDDLE => {
                if let Some(a) = item.app {
                    apps::launch(&self.apps[a]);
                }
            }
            _ => {
                if item.windows.is_empty() {
                    if let Some(a) = item.app {
                        apps::launch(&self.apps[a]);
                    }
                } else {
                    // Focus the app; when it already has focus, go to its next window.
                    let wins = item.windows.clone();
                    let cur = self.windows.iter().position(|w| w.focused && wins.contains(&w.id));
                    let target = match cur {
                        Some(_) => {
                            let fid = self.windows.iter().find(|w| w.focused).map(|w| w.id).unwrap_or(0);
                            let k = wins.iter().position(|&id| id == fid).unwrap_or(0);
                            wins[(k + 1) % wins.len()]
                        }
                        None => wins[0],
                    };
                    if let Some(ipc) = self.ipc.as_mut() {
                        ipc.command(&format!("[con_id={target}] focus"));
                    }
                }
            }
        }
    }

    // ---------- painting ----------

    /// Breaks the gradient's 8-bit bands with a fixed ±1 ordered noise.
    fn dither(pm: &mut Pixmap) {
        const BAYER: [[i16; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
        let w = pm.width() as usize;
        for (i, px) in pm.data_mut().chunks_exact_mut(4).enumerate() {
            let (x, y) = (i % w, i / w);
            let d = BAYER[y & 3][x & 3] / 8 - 1;
            for c in &mut px[..3] {
                *c = (*c as i16 + d).clamp(0, 255) as u8;
            }
        }
    }

    fn paint_wallpaper(pm: &mut Pixmap, which: usize, dither: bool) {
        let (w, h) = (pm.width() as f32, pm.height() as f32);
        let full = aura_ui::tiny_skia::Rect::from_xywh(0.0, 0.0, w, h).unwrap();
        let (stops, l1, l2) = WALLPAPERS[which.min(WALLPAPERS.len() - 1)];
        let c = |(r, g, b): Rgb, a: f32| rgba(r, g, b, a);
        let base = LinearGradient::new(
            Point::from_xy(0.0, 0.0),
            Point::from_xy(w, h),
            vec![
                GradientStop::new(0.0, c(stops[0], 1.0)),
                GradientStop::new(0.55, c(stops[1], 1.0)),
                GradientStop::new(1.0, c(stops[2], 1.0)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        );
        if let Some(shader) = base {
            let mut p = solid(Color::BLACK);
            p.shader = shader;
            pm.fill_rect(full, &p, Transform::identity(), None);
        }
        for (cx, cy, r, (col, a)) in [(w * 0.18, h * 0.12, w * 0.55, l1), (w * 0.85, h * 0.95, w * 0.5, l2)] {
            let g = RadialGradient::new(
                Point::from_xy(cx, cy),
                Point::from_xy(cx, cy),
                r,
                vec![GradientStop::new(0.0, c(col, a)), GradientStop::new(1.0, rgba(0, 0, 0, 0.0))],
                SpreadMode::Pad,
                Transform::identity(),
            );
            if let Some(shader) = g {
                let mut p = solid(Color::BLACK);
                p.shader = shader;
                pm.fill_rect(full, &p, Transform::identity(), None);
            }
        }
        if dither {
            Self::dither(pm);
        }
    }

    /// The wallpaper, rendered once per preset and size, then only copied.
    fn paint_background(&mut self, pm: &mut Canvas) {
        let (w, h) = (pm.width(), pm.height());
        let which = self.settings.wallpaper;
        if !self.wall.as_ref().is_some_and(|(k, p)| *k == which && p.width() == w && p.height() == h) {
            self.wall = Pixmap::new(w, h).map(|mut p| {
                Self::paint_wallpaper(&mut p, which, true);
                (which, p)
            });
        }
        if let Some((_, p)) = &self.wall {
            pm.draw_pixmap(0, 0, p.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        }
    }

    /// Re-reads Wi-Fi and battery (they are shown from these values).
    fn read_status(&mut self) {
        self.wifi = system::wifi_quality();
        self.bat = battery();
    }

    fn paint_bar(&mut self, pm: &mut Canvas) {
        let w = pm.width() as f32;
        fill_rect(pm, 0.0, 0.0, w, BAR_H as f32, rgba(12, 14, 20, 0.82));
        fill_rect(pm, 0.0, BAR_H as f32 - 1.0, w, 1.0, rgba(255, 255, 255, 0.06));
        self.bar_btns.clear();
        let open = self.overlay.as_ref().filter(|_| !self.ov_closing).map(|_| self.mode);
        let fx = &self.bar_fx;
        let button_bg = |pm: &mut Canvas, r: R, m: Mode, _: Option<Mode>| {
            if open == Some(m) {
                widgets::highlight(pm, r, 8.0, 0.16, 1.0);
            } else {
                widgets::highlight(pm, r, 8.0, 0.10, fx.get(m));
            }
        };

        // Launcher button: a 3x3 grid of dots.
        let lb = (6.0, 3.0, 36.0, 24.0);
        button_bg(pm, lb, Mode::Launcher, self.bar_hover);
        let (cx, cy) = (lb.0 + lb.2 / 2.0, lb.1 + lb.3 / 2.0);
        for i in -1..=1 {
            for j in -1..=1 {
                fill_circle(pm, cx + i as f32 * 5.5, cy + j as f32 * 5.5, 1.7, fg());
            }
        }
        self.bar_btns.push((lb, Mode::Launcher));

        // Chat button: shows or hides aura-chat on the left.
        let cb = (lb.0 + lb.2 + 4.0, 3.0, 34.0, 24.0);
        button_bg(pm, cb, Mode::Chat, self.bar_hover);
        icons::chat(pm, cb.0 + cb.2 / 2.0, cb.1 + cb.3 / 2.0 + 1.0, 16.0, fg());
        self.bar_btns.push((cb, Mode::Chat));

        let now = Local::now();
        let time = format!("{:02}:{:02}", now.hour(), now.minute());
        let tw = self.text.width(&time, 14.0, Weight::Medium);
        self.text.draw(pm, &time, ((w - tw) / 2.0).round(), 20.0, 14.0, Weight::Medium, fg());

        // Power button, right edge.
        let pb = (w - 38.0, 3.0, 32.0, 24.0);
        button_bg(pm, pb, Mode::Power, self.bar_hover);
        icons::power(pm, pb.0 + pb.2 / 2.0, pb.1 + pb.3 / 2.0, 15.0, fg());
        self.bar_btns.push((pb, Mode::Power));

        // Status button: Wi-Fi, volume, battery (read once a minute, not per frame).
        let wifi = self.wifi.clone();
        let bat = self.bat;
        let bat_label = bat.map(|(c, _)| format!("{c}%"));
        let mut sw = 12.0 + 18.0 + 8.0 + 18.0 + 10.0;
        if let Some(l) = &bat_label {
            sw += 30.0 + self.text.width(l, 13.0, Weight::Regular);
        }
        let sb = (pb.0 - 6.0 - sw, 3.0, sw, 24.0);
        button_bg(pm, sb, Mode::Quick, self.bar_hover);
        let mut x = sb.0 + 12.0;
        let wl = wifi.as_ref().map(|(_, q)| wifi_level(*q)).unwrap_or(0);
        icons::wifi(pm, x + 9.0, 15.0, 17.0, wl, fg(), rgba(232, 235, 242, 0.28));
        x += 18.0 + 8.0;
        let (vol, muted) = self.volume.unwrap_or((0.0, true));
        icons::speaker(pm, x + 9.0, 15.0, 17.0, muted || vol <= 0.0, vol, fg());
        x += 18.0 + 10.0;
        if let (Some((cap, charging)), Some(label)) = (bat, &bat_label) {
            let (bx, by) = (x, 10.0);
            fill_rrect(pm, bx, by, 22.0, 11.0, 3.0, rgba(232, 235, 242, 0.55));
            fill_rrect(pm, bx + 1.5, by + 1.5, 19.0, 8.0, 2.0, rgba(12, 14, 20, 1.0));
            let level = if cap <= 15 && !charging { rgba(240, 100, 90, 1.0) } else { fg() };
            fill_rrect(pm, bx + 2.5, by + 2.5, 17.0 * cap.min(100) as f32 / 100.0, 6.0, 1.5, level);
            fill_rect(pm, bx + 22.5, by + 3.5, 2.0, 4.0, rgba(232, 235, 242, 0.55));
            self.text.draw(pm, label, (bx + 30.0).round(), 20.0, 13.0, Weight::Regular, dim());
        }
        self.bar_btns.push((sb, Mode::Quick));

        let date = self.lang.date(&now);
        let dw = self.text.width(&date, 13.0, Weight::Regular);
        self.text.draw(pm, &date, (sb.0 - 10.0 - dw).round(), 20.0, 13.0, Weight::Regular, dim());
    }

    fn backdrop(&self) -> Color {
        match self.mode {
            Mode::Launcher => rgba(9, 11, 17, 0.86),
            Mode::Settings => rgba(0, 0, 0, 0.35),
            _ => rgba(0, 0, 0, 0.18),
        }
    }

    fn paint_overlay(&mut self, pm: &mut Canvas) {
        let (w, h) = (pm.width(), pm.height());
        let bd = self.backdrop();
        if !self.cpu_fade() {
            fill_rect(pm, 0.0, 0.0, w as f32, h as f32, bd);
            return self.paint_view(pm);
        }
        // Moving: the view is painted once into a layer, then each frame only blends
        // that layer, faded and slid by the animation.
        let t = self.ov_anim.value();
        fill_rect(pm, 0.0, 0.0, w as f32, h as f32, aura_ui::color::fade(bd, t));
        if self.ov_cache.is_none() {
            if let Some(mut layer) = Pixmap::new(w, h) {
                self.paint_view(&mut Canvas::new(layer.as_mut(), 0, 0, w, h));
                let area = opaque_area(&layer);
                self.ov_cache = Some((layer, area));
            }
        }
        if let Some((layer, area)) = &self.ov_cache {
            let dy = ((1.0 - t) * 14.0).round();
            let pat = aura_ui::tiny_skia::Pattern::new(
                layer.as_ref(),
                SpreadMode::Pad,
                aura_ui::tiny_skia::FilterQuality::Nearest,
                t,
                Transform::from_translate(0.0, dy),
            );
            let mut p = solid(Color::BLACK);
            p.shader = pat;
            p.anti_alias = false;
            if let Some(r) = aura_ui::tiny_skia::Rect::from_xywh(area.0, area.1 + dy, area.2, area.3) {
                pm.fill_rect(r, &p, Transform::identity(), None);
            }
        }
    }

    fn paint_view(&mut self, pm: &mut Canvas) {
        self.hits.clear();
        self.tracks.clear();
        self.panel_rect = None;
        match self.mode {
            Mode::Launcher => self.paint_launcher(pm),
            Mode::Quick => self.paint_quick(pm),
            Mode::Power => self.paint_power(pm),
            Mode::Settings => self.paint_settings(pm),
            Mode::Chat => {}
        }
    }

    fn paint_launcher(&mut self, pm: &mut Canvas) {
        let (w, h) = (pm.width() as f32, pm.height() as f32);

        // Search field.
        let sw = (w - 64.0).min(460.0);
        let (sx, sy, sh) = (((w - sw) / 2.0).round(), 44.0, 40.0);
        self.search_rect = (sx, sy, sw, sh);
        fill_rrect(pm, sx, sy, sw, sh, sh / 2.0, rgba(255, 255, 255, 0.09));
        let (gx, gy) = (sx + 22.0, sy + sh / 2.0 - 1.0);
        let stroke = Stroke { width: 2.0, ..Stroke::default() };
        let icon_paint = solid(rgba(200, 205, 216, 0.9));
        if let Some(c) = PathBuilder::from_circle(gx, gy, 6.0) {
            pm.stroke_path(&c, &icon_paint, &stroke, Transform::identity(), None);
        }
        let mut pb = PathBuilder::new();
        pb.move_to(gx + 4.5, gy + 4.5);
        pb.line_to(gx + 9.0, gy + 9.0);
        if let Some(l) = pb.finish() {
            pm.stroke_path(&l, &icon_paint, &stroke, Transform::identity(), None);
        }
        let tx = sx + 42.0;
        if self.query.is_empty() {
            self.text.draw(pm, self.lang.t("search"), tx, sy + 26.0, 15.0, Weight::Regular, rgba(150, 157, 172, 1.0));
            fill_rect(pm, tx - 2.0, sy + 11.0, 1.5, 18.0, accent());
        } else {
            let end = self.text.draw(pm, &self.query, tx, sy + 26.0, 15.0, Weight::Regular, fg());
            fill_rect(pm, end + 1.0, sy + 11.0, 1.5, 18.0, accent());
        }

        // Grid of apps.
        let list = self.filtered();
        if self.selected >= list.len() {
            self.selected = list.len().saturating_sub(1);
        }
        self.panel_rect = Some(self.search_rect);
        if list.is_empty() {
            let msg = self.lang.t("nothing");
            let mw = self.text.width(msg, 15.0, Weight::Regular);
            self.text.draw(pm, msg, ((w - mw) / 2.0).round(), 150.0, 15.0, Weight::Regular, rgba(150, 157, 172, 1.0));
            return;
        }
        let cols = (((w - 64.0) / TILE_W).floor() as usize).clamp(1, 7).min(list.len());
        let gw = cols as f32 * TILE_W;
        let x0 = ((w - gw) / 2.0).round();
        let y0 = 112.0;
        let icon = apps::ICON as f32;
        for (n, &i) in list.iter().enumerate() {
            let (c, r) = (n % cols, n / cols);
            let (x, y) = (x0 + c as f32 * TILE_W, y0 + r as f32 * TILE_H);
            if y + TILE_H > h {
                break;
            }
            let rect = (x + 4.0, y + 2.0, TILE_W - 8.0, TILE_H - 4.0);
            widgets::highlight(pm, rect, 14.0, 0.13, self.sel_fx.get(n));
            let name = self.apps[i].name.clone();
            app_icon(pm, &mut self.text, Some(&self.apps[i]), &name, x + (TILE_W - icon) / 2.0, y + 14.0, icon);
            let label = self.text.fit(&name, 13.0, Weight::Regular, TILE_W - 16.0);
            let lw = self.text.width(&label, 13.0, Weight::Regular);
            self.text.draw(pm, &label, (x + (TILE_W - lw) / 2.0).round(), y + 88.0, 13.0, Weight::Regular, fg());
            self.hits.push((rect, Hit::Tile(n)));
        }
    }

    fn slider(&mut self, pm: &mut Canvas, x0: f32, x1: f32, cy: f32, value: f32, which: Slider, active: bool) {
        widgets::slider(pm, x0, x1, cy, value, active);
        self.tracks.push((which, x0, x1));
        self.hits.push(((x0 - 10.0, cy - 16.0, x1 - x0 + 20.0, 32.0), Hit::Slider(which)));
    }

    fn paint_quick(&mut self, pm: &mut Canvas) {
        let w = pm.width() as f32;
        let pw = 320.0;
        let bat = self.bat;
        let ph = 16.0 + 56.0 + 12.0 + 44.0 + 44.0 + if bat.is_some() { 40.0 } else { 0.0 } + 8.0 + 36.0 + 12.0;
        let r = (w - 12.0 - pw, BAR_H as f32 + 6.0, pw, ph);
        card(pm, r);
        self.panel_rect = Some(r);
        let (x, mut y) = (r.0 + 16.0, r.1 + 16.0);
        let inner = pw - 32.0;

        // Wi-Fi card.
        let wifi = self.wifi.clone();
        fill_rrect(pm, x, y, inner, 56.0, 12.0, rgba(255, 255, 255, 0.05));
        let level = wifi.as_ref().map(|(_, q)| wifi_level(*q)).unwrap_or(0);
        let on = if level > 0 { accent() } else { dim() };
        fill_circle(pm, x + 28.0, y + 28.0, 18.0, if level > 0 { rgba(ACCENT.0, ACCENT.1, ACCENT.2, 0.18) } else { rgba(255, 255, 255, 0.06) });
        icons::wifi(pm, x + 28.0, y + 28.0, 20.0, level, on, rgba(232, 235, 242, 0.25));
        self.text.draw(pm, self.lang.t("wifi"), x + 56.0, y + 25.0, 14.0, Weight::Medium, fg());
        let sub = match (&self.wifi_ssid, &wifi) {
            (Some(s), Some(_)) => s.clone(),
            _ => self.lang.t("offline").to_string(),
        };
        let sub = self.text.fit(&sub, 12.0, Weight::Regular, inner - 110.0);
        self.text.draw(pm, &sub, x + 56.0, y + 43.0, 12.0, Weight::Regular, dim());
        if let Some((_, q)) = wifi {
            let pct = format!("{}%", (q * 100.0).round());
            let tw = self.text.width(&pct, 12.0, Weight::Regular);
            self.text.draw(pm, &pct, x + inner - 14.0 - tw, y + 34.0, 12.0, Weight::Regular, dim());
        }
        y += 56.0 + 12.0;

        // Brightness.
        let row_cy = y + 22.0;
        icons::sun(pm, x + 12.0, row_cy, 20.0, fg());
        if self.backlight.is_some() {
            let v = self.bright;
            self.slider(pm, x + 40.0, x + inner - 8.0, row_cy, v, Slider::Brightness, true);
        }
        y += 44.0;

        // Volume (the speaker mutes).
        let row_cy = y + 22.0;
        let (vol, muted) = self.volume.unwrap_or((0.0, true));
        let mute_r = (x - 4.0, row_cy - 16.0, 32.0, 32.0);
        widgets::highlight(pm, mute_r, 10.0, 0.08, self.ov_fx.get(Hit::Mute));
        icons::speaker(pm, x + 12.0, row_cy, 20.0, muted, vol, fg());
        self.hits.push((mute_r, Hit::Mute));
        if self.volume.is_some() {
            self.slider(pm, x + 40.0, x + inner - 8.0, row_cy, vol, Slider::Volume, !muted);
        }
        y += 44.0;

        if let Some((cap, charging)) = bat {
            let label = format!(
                "{} {}%{}",
                self.lang.t("battery"),
                cap,
                if charging { format!(", {}", self.lang.t("charging")) } else { String::new() }
            );
            self.text.draw(pm, &label, x + 4.0, y + 26.0, 13.0, Weight::Regular, dim());
            y += 40.0;
        }

        // Settings button, bottom right.
        y += 8.0;
        let gb = (x + inner - 36.0, y, 36.0, 36.0);
        let hv = self.ov_fx.get(Hit::OpenSettings);
        fill_rrect(pm, gb.0, gb.1, gb.2, gb.3, 18.0, rgba(255, 255, 255, 0.07 + 0.07 * hv));
        let hole = aura_ui::color::mix(rgba(44, 47, 57, 1.0), rgba(70, 73, 83, 1.0), hv);
        icons::gear(pm, gb.0 + 18.0, gb.1 + 18.0, 20.0, fg(), hole);
        self.hits.push((gb, Hit::OpenSettings));
    }

    fn paint_power(&mut self, pm: &mut Canvas) {
        let w = pm.width() as f32;
        let items = [
            (PowerItem::Lock, "lock"),
            (PowerItem::Suspend, "suspend"),
            (PowerItem::Logout, "logout"),
            (PowerItem::Reboot, "reboot"),
            (PowerItem::Poweroff, "poweroff"),
        ];
        let pw = 230.0;
        let ih = 40.0;
        let ph = 8.0 + ih * items.len() as f32 + 9.0 + 8.0;
        let r = (w - 12.0 - pw, BAR_H as f32 + 6.0, pw, ph);
        card(pm, r);
        self.panel_rect = Some(r);
        let mut y = r.1 + 8.0;
        for (item, key) in items {
            if item == PowerItem::Reboot {
                fill_rect(pm, r.0 + 14.0, y + 4.0, pw - 28.0, 1.0, rgba(255, 255, 255, 0.08));
                y += 9.0;
            }
            let ir = (r.0 + 6.0, y, pw - 12.0, ih);
            let hv = self.ov_fx.get(Hit::Item(item));
            widgets::highlight(pm, ir, 10.0, 0.08, hv);
            let (icx, icy) = (ir.0 + 22.0, y + ih / 2.0);
            let col = if item == PowerItem::Poweroff { rgba(255, 128, 118, 1.0) } else { fg() };
            match item {
                PowerItem::Lock => icons::lock(pm, icx, icy, 18.0, col),
                PowerItem::Suspend => {
                    let lit = rgba(PANEL_BG.0 + 20, PANEL_BG.1 + 20, PANEL_BG.2 + 20, 1.0);
                    let bg = aura_ui::color::mix(panel_bg(), lit, hv);
                    icons::moon(pm, icx, icy, 18.0, col, bg)
                }
                PowerItem::Logout => icons::logout(pm, icx, icy, 18.0, col),
                PowerItem::Reboot => icons::restart(pm, icx, icy, 18.0, col),
                PowerItem::Poweroff => icons::power(pm, icx, icy, 18.0, col),
            }
            self.text.draw(pm, self.lang.t(key), ir.0 + 44.0, y + 25.0, 14.0, Weight::Regular, col);
            self.hits.push((ir, Hit::Item(item)));
            y += ih;
        }
    }

    fn paint_settings(&mut self, pm: &mut Canvas) {
        let (w, h) = (pm.width() as f32, pm.height() as f32);
        let pw = (w - 48.0).min(600.0);
        let ph = (h - BAR_H as f32 - 32.0).min(520.0);
        let r = (((w - pw) / 2.0).round(), BAR_H as f32 + 16.0, pw, ph);
        card(pm, r);
        self.panel_rect = Some(r);
        let (x0, inner) = (r.0 + 24.0, pw - 48.0);
        let mut y = r.1 + 22.0;

        self.text.draw(pm, self.lang.t("settings"), x0, y + 18.0, 18.0, Weight::Medium, fg());
        // Close button.
        let cb = (r.0 + pw - 48.0, r.1 + 14.0, 32.0, 32.0);
        widgets::highlight(pm, cb, 16.0, 0.10, self.ov_fx.get(Hit::Close));
        let mut pb = PathBuilder::new();
        let (ccx, ccy, d) = (cb.0 + 16.0, cb.1 + 16.0, 5.5);
        pb.move_to(ccx - d, ccy - d);
        pb.line_to(ccx + d, ccy + d);
        pb.move_to(ccx + d, ccy - d);
        pb.line_to(ccx - d, ccy + d);
        if let Some(p) = pb.finish() {
            let st = Stroke { width: 2.0, line_cap: aura_ui::tiny_skia::LineCap::Round, ..Stroke::default() };
            pm.stroke_path(&p, &solid(fg()), &st, Transform::identity(), None);
        }
        self.hits.push((cb, Hit::Close));
        y += 44.0;

        let section = |s: &mut State, pm: &mut Canvas, y: f32, key: &str| {
            s.text.draw(pm, s.lang.t(key), x0, y + 12.0, 12.0, Weight::Medium, dim());
        };
        let row = |s: &mut State, pm: &mut Canvas, y: f32, key: &str, hit: Hit, t: f32| {
            let rr = (x0 - 8.0, y, inner + 16.0, 40.0);
            widgets::highlight(pm, rr, 10.0, 0.05, s.ov_fx.get(hit));
            s.text.draw(pm, s.lang.t(key), x0, y + 25.0, 14.0, Weight::Regular, fg());
            widgets::switch(pm, x0 + inner - 40.0, y + 9.0, t);
            s.hits.push((rr, hit));
        };

        // Dock.
        section(self, pm, y, "dock");
        y += 22.0;
        let dock_t = self.switches[0].value();
        row(self, pm, y, "show_dock", Hit::Toggle(SetKey::Dock), dock_t);
        y += 42.0;
        let ih_t = self.switches[1].value();
        row(self, pm, y, "intellihide", Hit::Toggle(SetKey::Intellihide), ih_t);
        y += 42.0;
        self.text.draw(pm, self.lang.t("icon_size"), x0, y + 25.0, 14.0, Weight::Regular, fg());
        let seg_w = 78.0;
        let sx = x0 + inner - 3.0 * seg_w;
        fill_rrect(pm, sx, y + 6.0, 3.0 * seg_w, 28.0, 14.0, rgba(255, 255, 255, 0.07));
        for (i, key) in ["small", "medium", "large"].iter().enumerate() {
            let sr = (sx + i as f32 * seg_w, y + 6.0, seg_w, 28.0);
            if self.settings.dock_size == i {
                fill_rrect(pm, sr.0 + 2.0, sr.1 + 2.0, sr.2 - 4.0, sr.3 - 4.0, 12.0, accent());
            } else {
                widgets::highlight(pm, (sr.0 + 2.0, sr.1 + 2.0, sr.2 - 4.0, sr.3 - 4.0), 12.0, 0.08, self.ov_fx.get(Hit::Size(i)));
            }
            let label = self.lang.t(key);
            let lw = self.text.width(label, 13.0, Weight::Regular);
            self.text.draw(pm, label, (sr.0 + (seg_w - lw) / 2.0).round(), sr.1 + 19.0, 13.0, Weight::Regular, fg());
            self.hits.push((sr, Hit::Size(i)));
        }
        y += 52.0;

        // Background.
        section(self, pm, y, "background");
        y += 24.0;
        for i in 0..WALLPAPERS.len() {
            let sw = (x0 + i as f32 * 110.0, y, 96.0, 54.0);
            // Thumbnails are painted once and kept.
            if self.thumbs.len() <= i {
                self.thumbs = (0..WALLPAPERS.len())
                    .filter_map(|k| {
                        let mut t = Pixmap::new(96, 54)?;
                        Self::paint_wallpaper(&mut t, k, false);
                        Some(t)
                    })
                    .collect();
            }
            if let Some(thumb) = self.thumbs.get(i) {
                pm.draw_pixmap(sw.0 as i32, sw.1 as i32, thumb.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
            }
            let hv = self.ov_fx.get(Hit::Wallpaper(i));
            let ring = if self.settings.wallpaper == i {
                Some(accent())
            } else if hv > 0.004 {
                Some(rgba(255, 255, 255, 0.4 * hv))
            } else {
                None
            };
            if let Some(c) = ring {
                let mut pb = PathBuilder::new();
                pb.push_rect(aura_ui::tiny_skia::Rect::from_xywh(sw.0 - 2.0, sw.1 - 2.0, sw.2 + 4.0, sw.3 + 4.0).unwrap());
                if let Some(p) = pb.finish() {
                    pm.stroke_path(&p, &solid(c), &Stroke { width: 2.0, ..Stroke::default() }, Transform::identity(), None);
                }
            }
            let label = self.lang.t(["wp0", "wp1", "wp2"][i]);
            self.text.draw(pm, label, sw.0, sw.1 + sw.3 + 17.0, 12.0, Weight::Regular, dim());
            self.hits.push(((sw.0, sw.1, sw.2, sw.3 + 22.0), Hit::Wallpaper(i)));
        }
        y += 54.0 + 32.0;

        // Apps in the dock: every app, the pinned ones marked.
        section(self, pm, y, "dock_apps");
        y += 24.0;
        let cell = 64.0;
        let cols = ((inner + 8.0) / cell).floor().max(1.0) as usize;
        let bottom = r.1 + ph - 12.0;
        for i in 0..self.apps.len() {
            let (c, rr) = (i % cols, i / cols);
            let (cx, cy) = (x0 + c as f32 * cell, y + rr as f32 * (cell + 4.0));
            if cy + cell > bottom {
                break;
            }
            let pinned = self.settings.pinned.contains(&self.apps[i].id);
            let tile = (cx, cy, cell - 8.0, cell - 8.0);
            if pinned {
                fill_rrect(pm, tile.0, tile.1, tile.2, tile.3, 12.0, rgba(ACCENT.0, ACCENT.1, ACCENT.2, 0.22));
            } else {
                widgets::highlight(pm, tile, 12.0, 0.08, self.ov_fx.get(Hit::Pin(i)));
            }
            let name = self.apps[i].name.clone();
            app_icon(pm, &mut self.text, Some(&self.apps[i]), &name, cx + 8.0, cy + 8.0, cell - 24.0);
            if pinned {
                fill_circle(pm, tile.0 + tile.2 - 6.0, tile.1 + 6.0, 6.0, accent());
                let mut pb = PathBuilder::new();
                let (kx, ky) = (tile.0 + tile.2 - 6.0, tile.1 + 6.0);
                pb.move_to(kx - 3.0, ky);
                pb.line_to(kx - 1.0, ky + 2.0);
                pb.line_to(kx + 3.0, ky - 2.0);
                if let Some(p) = pb.finish() {
                    let st = Stroke { width: 1.6, line_cap: aura_ui::tiny_skia::LineCap::Round, ..Stroke::default() };
                    pm.stroke_path(&p, &solid(rgba(255, 255, 255, 1.0)), &st, Transform::identity(), None);
                }
            }
            self.hits.push((tile, Hit::Pin(i)));
        }
    }

    fn render(&mut self, kind: Kind) {
        let Some(mut surf) = self.surf(kind).take() else { return };
        if surf.configured && surf.ui.ready() {
            let (shm, qh) = (self.shm.clone(), self.qh.clone());
            let animate = self.animating(kind);
            surf.ui.draw(&shm, &qh, animate, |cv| match kind {
                Kind::Background => self.paint_background(cv),
                Kind::Bar => self.paint_bar(cv),
                Kind::Dock => self.paint_dock(cv),
                Kind::Overlay => self.paint_overlay(cv),
            });
        }
        *self.surf(kind) = Some(surf);
    }

    fn render_all(&mut self) {
        for k in [Kind::Background, Kind::Bar, Kind::Dock, Kind::Overlay] {
            self.render(k);
        }
    }

    // ---------- input ----------

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.iter().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }

    fn set_slider(&mut self, which: Slider, x: f32, final_value: bool) {
        let Some(&(_, x0, x1)) = self.tracks.iter().find(|(s, _, _)| *s == which) else { return };
        let v = ((x - x0) / (x1 - x0)).clamp(0.0, 1.0);
        match which {
            Slider::Brightness => {
                if let Some(b) = &self.backlight {
                    b.set(v);
                    self.bright = v;
                }
            }
            Slider::Volume => {
                // amixer is a process start: at most one every 80 ms while dragging.
                if final_value || self.last_volume_set.elapsed() > Duration::from_millis(80) {
                    system::set_volume(v);
                    self.last_volume_set = Instant::now();
                }
                self.volume = Some((v, false));
                self.mark(Kind::Bar);
            }
        }
        // Only the slider row changes while dragging.
        if let Some(&(r, _)) = self.hits.iter().find(|(_, h)| *h == Hit::Slider(which)) {
            self.mark_area(Kind::Overlay, aura_ui::geom::inflate(r, 4.0));
        }
    }

    fn pointer_moved(&mut self) {
        match self.pointer_on {
            Some(Kind::Bar) => {
                let h = self.bar_btns.iter().find(|(r, _)| inside(*r, self.px, self.py)).map(|(_, m)| *m);
                self.bar_hover = h;
                self.bar_fx.hover(h);
            }
            Some(Kind::Dock) => {
                let h = self.dock_hits.iter().find(|(r, _)| inside(*r, self.px, self.py)).map(|(_, i)| *i);
                self.dock_hover = h;
                self.dock_fx.hover(h);
            }
            Some(Kind::Overlay) => {
                if self.ov_closing {
                    return;
                }
                if let Some(d) = self.drag {
                    self.set_slider(d, self.px, false);
                    return;
                }
                let h = self.hit_at(self.px, self.py);
                if self.mode == Mode::Launcher {
                    if let Some(Hit::Tile(n)) = h {
                        if n != self.selected {
                            self.selected = n;
                            self.sel_fx.hover(Some(n));
                        }
                    }
                } else {
                    self.hover = h;
                    self.ov_fx.hover(h);
                }
            }
            _ => {}
        }
    }

    fn press(&mut self, button: u32) {
        match self.pointer_on {
            Some(Kind::Bar) if button == BTN_LEFT => {
                if let Some(&(_, m)) = self.bar_btns.iter().find(|(r, _)| inside(*r, self.px, self.py)) {
                    self.toggle(m);
                }
            }
            Some(Kind::Dock) => self.dock_click(button),
            Some(Kind::Overlay) if self.ov_closing => {}
            Some(Kind::Overlay) if button == BTN_LEFT => self.overlay_click(),
            Some(Kind::Overlay) if button == BTN_RIGHT && self.mode == Mode::Launcher => {
                // Right click on a launcher tile pins or unpins the app.
                if let Some(Hit::Tile(n)) = self.hit_at(self.px, self.py) {
                    if let Some(&i) = self.filtered().get(n) {
                        let id = self.apps[i].id.clone();
                        self.settings.toggle_pin(&id);
                        self.save_settings();
                    }
                }
            }
            _ => {}
        }
    }

    fn overlay_click(&mut self) {
        // The overlay covers the bar: its buttons still switch or close.
        if self.py < BAR_H as f32 {
            if let Some(&(_, m)) = self.bar_btns.iter().find(|(r, _)| inside(*r, self.px, self.py)) {
                self.toggle(m);
                return;
            }
        }
        match self.hit_at(self.px, self.py) {
            Some(Hit::Tile(n)) => {
                self.selected = n;
                self.launch_selected();
            }
            Some(Hit::Slider(s)) => {
                self.drag = Some(s);
                self.set_slider(s, self.px, false);
            }
            Some(Hit::Mute) => {
                system::toggle_mute();
                self.volume = system::volume();
                self.mark(Kind::Overlay);
                self.mark(Kind::Bar);
            }
            Some(Hit::Item(item)) => {
                self.close();
                match item {
                    PowerItem::Lock => system::lock(),
                    PowerItem::Suspend => system::suspend(),
                    PowerItem::Logout => system::logout(),
                    PowerItem::Reboot => system::reboot(),
                    PowerItem::Poweroff => system::poweroff(),
                }
            }
            Some(Hit::OpenSettings) => self.toggle(Mode::Settings),
            Some(Hit::Close) => self.close(),
            Some(Hit::Toggle(k)) => {
                let (i, on) = match k {
                    SetKey::Dock => {
                        self.settings.dock = !self.settings.dock;
                        (0, self.settings.dock)
                    }
                    SetKey::Intellihide => {
                        self.settings.intellihide = !self.settings.intellihide;
                        (1, self.settings.intellihide)
                    }
                };
                self.switches[i].to(if on { 1.0 } else { 0.0 }, anim::NORMAL, Ease::OutCubic);
                self.save_settings();
            }
            Some(Hit::Size(i)) => {
                self.settings.dock_size = i;
                self.save_settings();
            }
            Some(Hit::Wallpaper(i)) => {
                self.settings.wallpaper = i;
                self.save_settings();
                self.mark(Kind::Background);
            }
            Some(Hit::Pin(i)) => {
                let id = self.apps[i].id.clone();
                self.settings.toggle_pin(&id);
                self.save_settings();
            }
            None => {
                if !self.panel_rect.is_some_and(|r| inside(r, self.px, self.py)) {
                    self.close();
                }
            }
        }
    }

    fn release(&mut self) {
        if let Some(d) = self.drag.take() {
            self.set_slider(d, self.px, true);
        }
    }

    fn key(&mut self, raw: u32) {
        if self.overlay.is_none() || self.ov_closing {
            return;
        }
        let k = self.keymap.press(raw);
        if k.code == keys::code::ESC {
            return self.close();
        }
        if self.mode != Mode::Launcher {
            return;
        }
        let tiles: Vec<R> = self.hits.iter().filter(|(_, h)| matches!(h, Hit::Tile(_))).map(|(r, _)| *r).collect();
        let cols = tiles.first().map(|f| tiles.iter().filter(|r| (r.1 - f.1).abs() < 1.0).count()).unwrap_or(1).max(1);
        let n = self.filtered().len();
        let before = self.selected;
        match k.code {
            keys::code::ENTER => return self.launch_selected(),
            keys::code::BACKSPACE => {
                if self.query.pop().is_none() {
                    return;
                }
                self.selected = 0;
            }
            keys::code::LEFT => self.selected = self.selected.saturating_sub(1),
            keys::code::RIGHT => if self.selected + 1 < n { self.selected += 1 },
            keys::code::UP => self.selected = self.selected.saturating_sub(cols),
            keys::code::DOWN => if self.selected + cols < n { self.selected += cols },
            _ => match k.text() {
                Some(c) if self.query.chars().count() < 40 => {
                    self.query.push(c);
                    self.selected = 0;
                }
                _ => return,
            },
        }
        if k.code == 0 || k.code == keys::code::BACKSPACE {
            // The query changed: the grid changes.
            self.sel_fx.reset();
            self.sel_fx.hover(Some(self.selected));
            self.mark(Kind::Overlay);
        } else if self.selected != before {
            self.sel_fx.hover(Some(self.selected)); // the highlight fades across
        }
    }
}

// ---------- Wayland events ----------

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &WlRegistry, _: <WlRegistry as wayland_client::Proxy>::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

delegate_noop!(State: WlCompositor);
delegate_noop!(State: ZwlrLayerShellV1);
delegate_noop!(State: WpCursorShapeManagerV1);
delegate_noop!(State: WpCursorShapeDeviceV1);
aura_ui::delegate_ui!(State);
delegate_noop!(State: ignore WlSurface);

impl Dispatch<ZwlrLayerSurfaceV1, Kind> for State {
    fn event(state: &mut Self, ls: &ZwlrLayerSurfaceV1, event: zwlr_layer_surface_v1::Event, kind: &Kind, _: &Connection, _: &QueueHandle<Self>) {
        match event {
            zwlr_layer_surface_v1::Event::Configure { serial, width, height } => {
                ls.ack_configure(serial);
                let mut size_changed = false;
                if let Some(s) = state.surf(*kind).as_mut() {
                    if &s.layer != ls {
                        return; // a configure for a surface already replaced
                    }
                    // Only a new size repaints: configures that just move the surface
                    // (the dock sliding) cost nothing.
                    size_changed = s.ui.resize(width, height);
                    s.configured = true;
                }
                // The output size is known once the background is laid out: place the dock.
                if size_changed && *kind == Kind::Background {
                    state.dock_geom = None;
                    state.update_dock();
                }
            }
            zwlr_layer_surface_v1::Event::Closed => {
                if let Some(s) = state.surf(*kind).take() {
                    s.destroy();
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(state: &mut Self, seat: &WlSeat, event: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_seat::Event::Capabilities { capabilities: WEnum::Value(caps) } = event {
            if caps.contains(wl_seat::Capability::Pointer) && state.pointer.is_none() {
                let p = seat.get_pointer(qh, ());
                state.cursor_dev = state.cursor_mgr.as_ref().map(|m| m.get_pointer(&p, qh, ()));
                state.pointer = Some(p);
            }
            if caps.contains(wl_seat::Capability::Keyboard) && state.keyboard.is_none() {
                state.keyboard = Some(seat.get_keyboard(qh, ()));
            }
        }
    }
}

impl Dispatch<WlPointer, ()> for State {
    fn event(state: &mut Self, _: &WlPointer, event: wl_pointer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        let kind_of = |state: &State, s: &WlSurface| -> Option<Kind> {
            if state.bar.as_ref().is_some_and(|b| &b.wl == s) {
                Some(Kind::Bar)
            } else if state.dock.as_ref().is_some_and(|b| &b.wl == s) {
                Some(Kind::Dock)
            } else if state.overlay.as_ref().is_some_and(|b| &b.wl == s) {
                Some(Kind::Overlay)
            } else if state.bg.as_ref().is_some_and(|b| &b.wl == s) {
                Some(Kind::Background)
            } else {
                None
            }
        };
        match event {
            wl_pointer::Event::Enter { serial, surface, surface_x, surface_y } => {
                state.pointer_on = kind_of(state, &surface);
                state.px = surface_x as f32;
                state.py = surface_y as f32;
                if let Some(d) = &state.cursor_dev {
                    d.set_shape(serial, wp_cursor_shape_device_v1::Shape::Default);
                }
                if state.pointer_on == Some(Kind::Dock) {
                    state.pointer_in_dock = true;
                    state.dock_hide_at = None;
                    state.update_dock();
                }
                state.pointer_moved();
            }
            wl_pointer::Event::Leave { .. } => {
                let was = state.pointer_on.take();
                state.bar_hover = None;
                state.bar_fx.hover(None);
                state.hover = None;
                state.ov_fx.hover(None);
                if was == Some(Kind::Dock) {
                    state.pointer_in_dock = false;
                    state.dock_hover = None;
                    state.dock_fx.hover(None);
                    state.dock_hide_at = Some(Instant::now() + DOCK_HIDE_DELAY);
                }
            }
            wl_pointer::Event::Motion { surface_x, surface_y, .. } => {
                state.px = surface_x as f32;
                state.py = surface_y as f32;
                state.pointer_moved();
            }
            wl_pointer::Event::Button { button, state: WEnum::Value(bs), .. } => match bs {
                wl_pointer::ButtonState::Pressed => state.press(button),
                wl_pointer::ButtonState::Released if button == BTN_LEFT => state.release(),
                _ => {}
            },
            _ => {}
        }
    }
}

impl Dispatch<WlKeyboard, ()> for State {
    fn event(state: &mut Self, _: &WlKeyboard, event: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_keyboard::Event::Keymap { format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1), fd, size } => {
                state.keymap.load(fd, size);
            }
            wl_keyboard::Event::Modifiers { mods_depressed, mods_latched, mods_locked, group, .. } => {
                state.keymap.modifiers(mods_depressed, mods_latched, mods_locked, group);
            }
            wl_keyboard::Event::Key { key, state: WEnum::Value(wl_keyboard::KeyState::Pressed), .. } => state.key(key),
            _ => {}
        }
    }
}

// ---------- main ----------

/// Shows or hides aura-chat; starts it when it is not running.
fn chat_toggle() {
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    let sent = UnixDatagram::unbound().and_then(|s| s.send_to(b"toggle", PathBuf::from(dir).join("aura-chat.sock")));
    if sent.is_err() {
        let _ = std::process::Command::new("sh").args(["-c", "setsid aura-chat show >/dev/null 2>&1 &"]).spawn();
    }
}

fn socket_path() -> PathBuf {
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    PathBuf::from(dir).join("aura-lite.sock")
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // `aura-lite wallpaper FILE.png WIDTH HEIGHT [PRESET]`: the background as a PNG
    // (the graphical login screen uses it).
    if args.get(1).map(String::as_str) == Some("wallpaper") {
        let num = |i: usize, d: u32| args.get(i).and_then(|v| v.parse().ok()).unwrap_or(d);
        let (Some(out), w, h) = (args.get(2), num(3, 1024), num(4, 600)) else {
            eprintln!("usage: aura-lite wallpaper FILE.png [WIDTH HEIGHT [PRESET]]");
            std::process::exit(2);
        };
        let mut pm = Pixmap::new(w.max(1), h.max(1)).expect("pixmap");
        State::paint_wallpaper(&mut pm, num(5, 0) as usize, true);
        if let Err(e) = pm.save_png(out) {
            eprintln!("aura-lite: {e}");
            std::process::exit(1);
        }
        return;
    }
    if let Some(cmd) = args.get(1) {
        if !["toggle", "quick", "power", "settings"].contains(&cmd.as_str()) {
            eprintln!("usage: aura-lite [toggle|quick|power|settings]");
            std::process::exit(2);
        }
        let s = UnixDatagram::unbound().expect("socket");
        if let Err(e) = s.send_to(cmd.as_bytes(), socket_path()) {
            eprintln!("aura-lite is not running ({e})");
            std::process::exit(1);
        }
        return;
    }

    let conn = Connection::connect_to_env().expect("no Wayland compositor (WAYLAND_DISPLAY)");
    let (globals, mut queue) = registry_queue_init::<State>(&conn).expect("registry");
    let qh = queue.handle();
    let compositor: WlCompositor = globals.bind(&qh, 4..=6, ()).expect("wl_compositor");
    let shm: WlShm = globals.bind(&qh, 1..=1, ()).expect("wl_shm");
    let layer_shell: ZwlrLayerShellV1 = globals.bind(&qh, 1..=4, ()).expect("the compositor has no wlr-layer-shell");
    let cursor_mgr: Option<WpCursorShapeManagerV1> = globals.bind(&qh, 1..=1, ()).ok();
    let alpha_mgr = if std::env::var_os("AURA_UI_CPU_FADE").is_some() { None } else { globals.bind(&qh, 1..=1, ()).ok() };
    let _seat: WlSeat = globals.bind(&qh, 1..=7, ()).expect("wl_seat");

    let mut state = State {
        qh: qh.clone(),
        compositor,
        shm,
        layer_shell,
        cursor_mgr,
        alpha_mgr,
        cursor_dev: None,
        pointer: None,
        keyboard: None,
        bg: None,
        bar: None,
        dock: None,
        overlay: None,
        mode: Mode::Launcher,
        pointer_on: None,
        px: 0.0,
        py: 0.0,
        bar_btns: Vec::new(),
        bar_hover: None,
        text: Text::new(),
        lang: Lang::from_env(),
        settings: Settings::load(),
        apps: Vec::new(),
        query: String::new(),
        selected: 0,
        search_rect: (0.0, 0.0, 0.0, 0.0),
        hits: Vec::new(),
        panel_rect: None,
        hover: None,
        tracks: Vec::new(),
        drag: None,
        last_volume_set: Instant::now(),
        ipc: sway::Ipc::connect(),
        windows: Vec::new(),
        dock_items: Vec::new(),
        dock_hits: Vec::new(),
        dock_hover: None,
        dock_geom: None,
        pointer_in_dock: false,
        dock_hide_at: None,
        backlight: system::Backlight::find(),
        bright: 0.0,
        volume: system::volume(),
        wifi_ssid: None,
        minute: u32::MAX,
        ov_anim: Anim::new(0.0),
        ov_closing: false,
        ov_idle: None,
        ov_alpha: false,
        ov_cache: None,
        ov_fx: Fades::default(),
        sel_fx: Fades::default(),
        bar_fx: Fades::default(),
        dock_fx: Fades::default(),
        switches: [Anim::new(0.0), Anim::new(0.0)],
        dock_slide: Anim::new(0.0),
        dock_up: true,
        dock_margin: 0,
        bar_fx_running: false,
        dock_fx_running: false,
        ov_fx_running: false,
        wall: None,
        thumbs: Vec::new(),
        keymap: Keymap::default(),
        wifi: None,
        bat: None,
    };
    state.switches[0].set(if state.settings.dock { 1.0 } else { 0.0 });
    state.switches[1].set(if state.settings.intellihide { 1.0 } else { 0.0 });
    if std::env::var("AURA_NO_BACKGROUND").is_err() {
        state.bg = Some(state.make(Kind::Background));
    }
    state.bar = Some(state.make(Kind::Bar));
    state.apps = apps::load(state.lang.code());
    state.refresh_windows();

    let path = socket_path();
    let _ = std::fs::remove_file(&path);
    let sock = UnixDatagram::bind(&path).expect("control socket");
    sock.set_nonblocking(true).ok();

    loop {
        state.tick();
        state.render_all();
        queue.flush().ok();
        let Some(guard) = queue.prepare_read() else {
            queue.dispatch_pending(&mut state).expect("wayland dispatch");
            continue;
        };
        let now = Local::now();
        let mut timeout = ((60 - now.second()) * 1000).saturating_sub(now.timestamp_subsec_millis()) as i32 + 20;
        if let Some(t) = state.dock_hide_at {
            timeout = timeout.min(t.saturating_duration_since(Instant::now()).as_millis() as i32 + 5);
        }
        // Animations advance on frame callbacks; this only covers a compositor that
        // stops sending them (a hidden output) so a motion still ends.
        if [Kind::Bar, Kind::Dock, Kind::Overlay].into_iter().any(|k| state.animating(k)) {
            timeout = timeout.min(40);
        }
        let (wl_ready, sock_ready, ipc_ready) = {
            let fd = guard.connection_fd();
            let mut fds = vec![PollFd::new(&fd, PollFlags::IN), PollFd::new(&sock, PollFlags::IN)];
            if let Some(ipc) = &state.ipc {
                fds.push(PollFd::new(&ipc.events, PollFlags::IN));
            }
            match poll(&mut fds, timeout) {
                Ok(_) => (
                    !fds[0].revents().is_empty(),
                    fds[1].revents().contains(PollFlags::IN),
                    fds.get(2).is_some_and(|f| !f.revents().is_empty()),
                ),
                Err(_) => (false, false, false),
            }
        };
        if wl_ready {
            if let Err(e) = guard.read() {
                if matches!(&e, wayland_client::backend::WaylandError::Io(io) if io.kind() == std::io::ErrorKind::WouldBlock) {
                    continue;
                }
                eprintln!("aura-lite: lost the compositor");
                break;
            }
        } else {
            drop(guard);
        }
        queue.dispatch_pending(&mut state).expect("wayland dispatch");
        if sock_ready {
            let mut buf = [0u8; 32];
            while let Ok(n) = sock.recv(&mut buf) {
                match &buf[..n] {
                    b"toggle" => state.toggle(Mode::Launcher),
                    b"quick" => state.toggle(Mode::Quick),
                    b"power" => state.toggle(Mode::Power),
                    b"settings" => state.toggle(Mode::Settings),
                    _ => {}
                }
            }
        }
        if ipc_ready {
            let (any, alive) = state.ipc.as_mut().map(|i| i.drain_events()).unwrap_or((false, false));
            if !alive {
                state.ipc = None;
            }
            if any {
                state.refresh_windows();
            }
        }
        if state.dock_hide_at.is_some_and(|t| Instant::now() >= t) {
            state.dock_hide_at = None;
            state.update_dock();
        }
        let m = Local::now().minute();
        if m != state.minute {
            state.minute = m;
            // Once a minute: clock, Wi-Fi level, battery, and the volume set elsewhere.
            state.volume = system::volume();
            state.read_status();
            state.mark(Kind::Bar);
        }
    }
    let _ = std::fs::remove_file(&path);
}
