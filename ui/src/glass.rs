//! Glass: frosted, translucent backgrounds for the shell's surfaces (window
//! bodies, the bar, the dock, menus and panels).
//!
//! A surface paints its body with [`fill`] instead of a plain rounded rectangle
//! and names its [`Kind`]. What that draws depends on [`mode`]:
//!
//! - [`Mode::Compositor`]: the compositor blurs what is behind the surface (SwayFX,
//!   started by lite-session as `LITE_COMPOSITOR=swayfx`, or any compositor that
//!   offers `ext-background-effect-v1` with blur). The body is the surface's own
//!   color at the kind's opacity (`glass.bar`, `glass.dock`, `glass.panel`,
//!   `glass.menu`; windows: `style.window_opacity`) over `glass.tint`. SwayFX
//!   blurs by layer namespace and app id (`/etc/lite/sway-swayfx.conf`, values
//!   from [`swayfx_commands`]); with the protocol, [`set_region`] names the exact
//!   areas.
//! - [`Mode::Wallpaper`]: no blur in the compositor (the netbook, pixman). Bar,
//!   dock, menus and panels copy their slice of a blurred copy of the wallpaper,
//!   made once per wallpaper, screen size and blur setting and kept on disk
//!   (`~/.cache/lite/glass/`), then tint and body on top, baked into one picture
//!   per surface area: a repaint costs one copy, as a plain fill would. Windows
//!   stay opaque: translucency without blur only adds clutter.
//! - [`Mode::Off`]: the body color as the theme gives it.
//!
//! `style.blur` chooses: `auto` is on where the compositor blurs and off
//! elsewhere, `on` also turns on the wallpaper copy where it does not, `off`
//! turns everything off. See docs/theming.md#glass.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;

use resvg::tiny_skia::{BlendMode, Color, FillRule, FilterQuality, Paint, Pattern, Pixmap, PixmapPaint, SpreadMode, Transform};
use wayland_client::protocol::wl_region::WlRegion;
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_protocols::ext::background_effect::v1::client::ext_background_effect_manager_v1::{self, ExtBackgroundEffectManagerV1};
use wayland_protocols::ext::background_effect::v1::client::ext_background_effect_surface_v1::ExtBackgroundEffectSurfaceV1;

use crate::app::{App, Cx, Id, Runtime};
use crate::canvas::{fill_rrect, round_corners, Canvas};
use crate::theme::{self, Entry};
use crate::R;

/// What a glass area belongs to; each has its own opacity key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Window,
    Bar,
    Dock,
    Panel,
    Menu,
}

impl Kind {
    /// The theme key of the body's opacity over the blur.
    pub fn opacity_key(self) -> &'static str {
        match self {
            Kind::Window => "style.window_opacity",
            Kind::Bar => "glass.bar",
            Kind::Dock => "glass.dock",
            Kind::Panel => "glass.panel",
            Kind::Menu => "glass.menu",
        }
    }
}

/// How glass is drawn now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Off,
    Compositor,
    Wallpaper,
}

/// The words of `style.blur`.
pub const BLUR: &[&str] = &["auto", "on", "off"];

/// The glass keys (registered with lite-ui's own, [`theme::BASE`]).
pub const ENTRIES: &[Entry] = &[
    Entry::choice("style.blur", "auto", BLUR),
    // SwayFX's blur_radius and blur_passes (its ranges, its defaults); the
    // wallpaper copy blurs as much.
    Entry::number("style.blur_radius", "5", 1.0, 10.0, 1.0),
    Entry::number("style.blur_passes", "2", 1.0, 6.0, 1.0),
    // Laid over the blur, under the body: darkens or colors the frost.
    Entry::color("glass.tint", "@shade/0%"),
    Entry::number("glass.bar", "0.6", 0.2, 1.0, 0.05),
    Entry::number("glass.dock", "0.9", 0.2, 1.0, 0.05),
    Entry::number("glass.panel", "0.75", 0.2, 1.0, 0.05),
    Entry::number("glass.menu", "0.8", 0.2, 1.0, 0.05),
];

/// The layer namespaces SwayFX blurs (`layer_effects` in sway-swayfx.conf).
pub const LAYER_NAMESPACES: &[&str] =
    &["lite-bar", "lite-bar-menu", "lite-dock", "lite-dock-menu", "lite-quick", "lite-power", "lite-launcher", "lite-settings", "lite-theme", "lite-chat", "lite-notifications", "lite-notifications-center", "lite-keyboard", "lite-clipboard", "lite-widgets", "lite-desktop-menu"];


// ---------- mode ----------

/// Started by lite-session under SwayFX.
pub fn swayfx() -> bool {
    static S: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *S.get_or_init(|| std::env::var("LITE_COMPOSITOR").is_ok_and(|v| v == "swayfx"))
}

thread_local! {
    /// The compositor announced blur through ext-background-effect-v1.
    static PROTOCOL_BLUR: Cell<bool> = const { Cell::new(false) };
    static MANAGER: RefCell<Option<ExtBackgroundEffectManagerV1>> = const { RefCell::new(None) };
    /// Effect objects of the surfaces that asked for a region.
    static EFFECTS: RefCell<Vec<(Id, ExtBackgroundEffectSurfaceV1)>> = const { RefCell::new(Vec::new()) };
    /// Where the surface being painted sits on the screen (logical pixels).
    static ORIGIN: Cell<Option<(f32, f32)>> = const { Cell::new(None) };
    /// The output's logical size.
    static SCREEN: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
    static FROST: RefCell<Frost> = RefCell::new(Frost::default());
}

/// Whether the compositor blurs behind surfaces.
pub fn compositor_can_blur() -> bool {
    swayfx() || PROTOCOL_BLUR.with(Cell::get)
}

/// How glass is drawn now (from `style.blur` and the compositor).
pub fn mode() -> Mode {
    let t = theme::current();
    if t.content_color() <= 0.0 {
        // Plain greys: the light choice blurs nothing.
        return Mode::Off;
    }
    let can = compositor_can_blur();
    match t.choice("style.blur") {
        "off" => Mode::Off,
        "on" if !can => Mode::Wallpaper,
        "on" => Mode::Compositor,
        _ if can => Mode::Compositor,
        _ => Mode::Off,
    }
}

/// Whether menus and the bar's popups are glass: whenever the blur is in use.
pub fn menus() -> bool {
    mode() != Mode::Off
}

/// Whether the compositor blurs what is under the layer surfaces.
pub fn blurs() -> bool {
    mode() == Mode::Compositor
}

/// How `kind` is drawn (the same for every kind; a window whose place on the
/// screen is not known yet is drawn opaque, see [`window_base`]).
pub fn mode_for(_kind: Kind) -> Mode {
    mode()
}

/// The compositor blurs behind Lite's windows (see `Theme::window_opacity`).
pub fn compositor_blur() -> bool {
    mode() == Mode::Compositor
}

/// The compositor draws the corners and the shadow of Lite's windows (SwayFX
/// started by lite-session): windows keep no shadow margin, their geometry is
/// the card (see `app::window_frame`). Independent of `style.blur`, so the
/// window size never changes with the theme.
pub fn compositor_frames() -> bool {
    swayfx()
}

/// The body color of `kind`: `color` itself, or at the kind's glass opacity.
pub fn body(kind: Kind, color: Color) -> Color {
    if mode_for(kind) == Mode::Off {
        return color;
    }
    let mut c = color;
    let a = theme::current().num(kind.opacity_key()).clamp(0.0, 1.0);
    // A window keeps a theme color that is already more see-through.
    c.set_alpha(if kind == Kind::Window { a.min(color.alpha()) } else { a });
    c
}

// ---------- painting ----------

/// Tells glass where the surface about to be painted sits on the screen, in
/// logical pixels; `None` after it (an area that does not know its place is
/// drawn without the wallpaper copy).
pub fn set_origin(at: Option<(f32, f32)>) {
    ORIGIN.with(|o| o.set(at));
}

/// The output's logical size (the app runtime reports it).
pub fn set_screen(size: (u32, u32)) {
    SCREEN.with(|s| s.set(size));
}

/// Paints the body of a glass area `r` with corners `radius`: `color` is what
/// the surface would paint without glass (its theme color).
pub fn fill(cv: &mut Canvas, kind: Kind, r: R, radius: f32, color: Color) {
    match mode_for(kind) {
        Mode::Off => fill_rrect(cv, r.0, r.1, r.2, r.3, radius, color),
        Mode::Compositor => {
            let tint = theme::current().color("glass.tint");
            if tint.alpha() > 0.0 {
                fill_rrect(cv, r.0, r.1, r.2, r.3, radius, tint);
            }
            fill_rrect(cv, r.0, r.1, r.2, r.3, radius, body(kind, color));
        }
        Mode::Wallpaper => {
            let Some(at) = ORIGIN.with(Cell::get) else {
                return fill_rrect(cv, r.0, r.1, r.2, r.3, radius, color);
            };
            if !cv.visible(r.0, r.1, r.2, r.3) {
                return;
            }
            let drawn = FROST.with(|f| f.borrow_mut().paint(cv, kind, r, radius, color, at));
            if !drawn {
                fill_rrect(cv, r.0, r.1, r.2, r.3, radius, color);
            }
        }
    }
}

/// The runtime filled the `w` x `h` device pixels of the window being painted with the
/// opaque `color`: [`fill_window`] need not do it again.
pub(crate) fn window_filled(color: Color, w: u32, h: u32) {
    BASE.with(|b| b.set(Some((color.to_color_u8(), w, h))));
}

/// Paints a window's whole body (what apps did with `cv.fill(panel)`): under
/// real blur `color` at `style.window_opacity`, replacing the runtime's base of
/// the same opacity; over the wallpaper copy nothing (the runtime laid it with
/// the body, [`window_base`]); otherwise `color` over the opaque base.
pub fn fill_window(cv: &mut Canvas, color: Color) {
    let c = body(Kind::Window, color);
    // The runtime has just filled it with this very color.
    if BASE.with(Cell::take) == Some((c.to_color_u8(), cv.raw_width(), cv.raw_height())) {
        return;
    }
    // Only under real blur does the body replace the runtime's base (which is
    // then at the same opacity); otherwise a translucent theme color is laid
    // over the opaque base, so no window shows the desktop through it.
    if WINDOW_BASE.with(Cell::get) {
        // The runtime laid the frosted wallpaper and this body under the app.
        return;
    }
    if c.alpha() < 1.0 && c.alpha() > 0.0 && mode_for(Kind::Window) == Mode::Compositor {
        cv.pixmap_mut().fill(c);
    } else {
        cv.fill(c);
    }
}

/// A card (shadow and edge, [`crate::widgets::card_shell`]) with a glass body.
pub fn card(cv: &mut Canvas, kind: Kind, r: R, radius: f32, color: Color) {
    if kind == Kind::Menu {
        crate::motion::layer(cv, r, radius);
        frost_under(cv, r, radius);
    }
    if crate::widgets::card_shell(cv, r, radius) {
        fill(cv, kind, r, radius, color);
    }
}

/// A menu drawn inside a surface: the compositor cannot blur what the app itself
/// painted under it, so that is blurred here, before the menu's shadow and body.
/// Nothing to do over a clear surface (the compositor's part) or with the blur off.
pub(crate) fn frost_under(cv: &mut Canvas, r: R, radius: f32) {
    if mode() != Mode::Compositor {
        return;
    }
    let t = theme::current();
    let sigma = t.num("style.blur_radius") * t.num("style.blur_passes") * 0.8;
    soften(cv, r, radius, sigma);
}

/// Blurs the pixels of `r` (corners `radius`) in place, at a quarter of the size.
fn soften(cv: &mut Canvas, r: R, radius: f32, sigma: f32) {
    const Q: usize = 4;
    let s = cv.scale();
    let (ox, oy) = cv.origin();
    let (cw, ch) = (cv.raw_width() as i32, cv.raw_height() as i32);
    let x0 = ((r.0 * s).floor() as i32 - ox).clamp(0, cw) as usize;
    let y0 = ((r.1 * s).floor() as i32 - oy).clamp(0, ch) as usize;
    let x1 = (((r.0 + r.2) * s).ceil() as i32 - ox).clamp(0, cw) as usize;
    let y1 = (((r.1 + r.3) * s).ceil() as i32 - oy).clamp(0, ch) as usize;
    let (w, h) = (x1 - x0, y1 - y0);
    let Some(mut small) = Pixmap::new(w.div_ceil(Q) as u32, h.div_ceil(Q) as u32) else { return };
    let stride = cw as usize * 4;
    let data = cv.data_mut();
    let (sw, mut painted) = (small.width() as usize, false);
    for (i, out) in small.data_mut().chunks_exact_mut(4).enumerate() {
        let (bx, by) = (x0 + i % sw * Q, y0 + i / sw * Q);
        let mut sum = [0u32; 4];
        let mut n = 0;
        for y in by..(by + Q).min(y1) {
            for p in data[y * stride + bx * 4..y * stride + (bx + Q).min(x1) * 4].chunks_exact(4) {
                for c in 0..4 {
                    sum[c] += p[c] as u32;
                }
                n += 1;
            }
        }
        for c in 0..4 {
            out[c] = (sum[c] / n.max(1)) as u8;
        }
        painted |= sum[3] > 0;
    }
    if !painted {
        return;
    }
    blur(&mut small, sigma * s / Q as f32);
    // The small picture's corner, where the canvas has it.
    let at = Transform::from_row(Q as f32, 0.0, 0.0, Q as f32, x0 as f32, y0 as f32);
    let paint = Paint {
        shader: Pattern::new(small.as_ref(), SpreadMode::Pad, FilterQuality::Bilinear, 1.0, at),
        blend_mode: BlendMode::Source,
        anti_alias: true,
        ..Paint::default()
    };
    let to_device = Transform::from_row(s, 0.0, 0.0, s, -ox as f32, -oy as f32);
    let Some(path) = crate::canvas::rrect_path(r.0, r.1, r.2, r.3, radius).and_then(|p| p.transform(to_device)) else { return };
    cv.pixmap_mut().fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
}

// ---------- windows over the wallpaper copy ----------

thread_local! {
    /// What the window being painted was just filled with, and the size of its canvas.
    static BASE: Cell<Option<(resvg::tiny_skia::ColorU8, u32, u32)>> = const { Cell::new(None) };
    /// The window being painted got the frosted base ([`window_base`]).
    static WINDOW_BASE: Cell<bool> = const { Cell::new(false) };
    static TRACKER: RefCell<Option<Tracker>> = const { RefCell::new(None) };
    /// A window move was started here; the next pointer event ends it.
    static MOVING: Cell<bool> = const { Cell::new(false) };
    /// The windows' places must be asked again ([`tracker_resync`]).
    static RESYNC: Cell<bool> = const { Cell::new(false) };
}

/// sway reports no event when a floating window is dragged, resized or placed
/// with `move position`, so the places are asked again (one tree) when such a
/// change may have ended: after a drag started here, when the pointer enters a
/// window (the end of a drag with the modifier key) and on a new size.
fn want_resync() {
    if TRACKER.with(|t| t.borrow().is_some()) {
        RESYNC.with(|r| r.set(true));
    }
}

/// A move of a window started here (see [`want_resync`]).
pub fn moving() {
    MOVING.with(|m| m.set(true));
}

/// A pointer event on a window; `enter` when it just came in.
pub fn pointer(enter: bool) {
    if MOVING.with(|m| m.replace(false)) || enter {
        want_resync();
    }
}

/// A window got a new size from the compositor.
pub fn configured() {
    want_resync();
}

/// Asks sway for the windows' places again when [`want_resync`] said so; the
/// windows whose place changed, to repaint.
pub fn tracker_resync<A: App>(cx: &mut Cx<A>) -> Vec<Id> {
    if !RESYNC.with(|r| r.replace(false)) {
        return Vec::new();
    }
    let sizes = cx.window_sizes();
    TRACKER.with(|t| t.borrow_mut().as_mut().map(|t| t.refresh(&sizes)).unwrap_or_default())
}

/// Lays a window's base where glass copies the wallpaper: the frosted slice
/// under the card, then `glass.tint` and the body color at the window's
/// opacity, into `area` (premultiplied RGBA, `lw`×`lh` device pixels, the
/// part of the card from device offset `off`). `surface` is the window's
/// surface on the screen (from sway, [`window_origin`]), `margin` the shadow
/// around the card. False (nothing laid) when glass does not copy the
/// wallpaper or the place is not known: the runtime lays the opaque base then.
#[allow(clippy::too_many_arguments)]
pub fn window_base(area: &mut [u8], lw: u32, lh: u32, off: (u32, u32), scale: f32, surface: Option<(f32, f32)>, margin: f32, color: Color) -> bool {
    WINDOW_BASE.with(|b| b.set(false));
    if mode() != Mode::Wallpaper {
        return false;
    }
    let Some(at) = surface else { return false };
    let body = body(Kind::Window, color);
    if body.alpha() >= 1.0 {
        return false;
    }
    let laid = FROST.with(|f| {
        let mut f = f.borrow_mut();
        let Some(key) = f.key() else { return false };
        let Some(img) = f.image(key) else { return false };
        let Some(mut pm) = resvg::tiny_skia::PixmapMut::from_bytes(area, lw, lh) else { return false };
        let origin = (at.0 + margin + off.0 as f32 / scale, at.1 + margin + off.1 as f32 / scale);
        bake_into(pm.data_mut(), lw as usize, img, SHRINK, origin, scale);
        true
    });
    if !laid {
        return false;
    }
    let t = theme::current();
    over(area, t.color("glass.tint"));
    over(area, body);
    WINDOW_BASE.with(|b| b.set(true));
    true
}

/// The window base of the last [`window_base`] is done with.
pub fn window_painted() {
    BASE.with(Cell::take);
    WINDOW_BASE.with(|b| b.set(false));
}

/// Where window surface `id` sits on the screen (logical pixels), as sway last
/// said; `None` while unknown. Asks sway (once, then follows its window events)
/// only while glass copies the wallpaper.
pub fn window_origin(id: Id) -> Option<(f32, f32)> {
    if mode() != Mode::Wallpaper {
        return None;
    }
    TRACKER.with(|t| {
        let mut t = t.borrow_mut();
        if t.is_none() {
            *t = Tracker::connect();
        }
        t.as_ref().and_then(|t| t.origin(id))
    })
}

/// The sway event socket to wait on, while windows are followed.
pub fn tracker_fd() -> Option<std::os::fd::RawFd> {
    use std::os::fd::AsRawFd;
    TRACKER.with(|t| t.borrow().as_ref().map(|t| t.events.as_raw_fd()))
}

/// Reads sway's window events; the windows whose place changed, to repaint.
pub fn tracker_ready<A: App>(cx: &mut Cx<A>) -> Vec<Id> {
    let sizes = cx.window_sizes();
    TRACKER.with(|t| {
        let mut t = t.borrow_mut();
        let Some(tr) = t.as_mut() else { return Vec::new() };
        let moved = tr.read(&sizes);
        if !tr.alive {
            *t = None;
        }
        moved
    })
}

/// A sway container of this process: its id, its surface here (once matched)
/// and its rect.
type Con = (i64, Option<Id>, (f32, f32, f32, f32));

/// Follows this process's windows in sway: one connection subscribed to window
/// and key binding events. Events about other processes' windows are skipped
/// without parsing.
struct Tracker {
    events: std::os::unix::net::UnixStream,
    pid: String,
    /// sway container id, its surface id here (once matched), and its rect.
    cons: Vec<Con>,
    alive: bool,
}

const IPC_SUBSCRIBE: u32 = 2;
const IPC_GET_TREE: u32 = 4;
const IPC_EVENT_WINDOW: u32 = 0x8000_0003;
const IPC_EVENT_BINDING: u32 = 0x8000_0005;

fn ipc_send(s: &mut std::os::unix::net::UnixStream, ty: u32, body: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut m = Vec::with_capacity(14 + body.len());
    m.extend_from_slice(b"i3-ipc");
    m.extend_from_slice(&(body.len() as u32).to_le_bytes());
    m.extend_from_slice(&ty.to_le_bytes());
    m.extend_from_slice(body.as_bytes());
    s.write_all(&m)
}

fn ipc_recv(s: &mut std::os::unix::net::UnixStream) -> std::io::Result<(u32, Vec<u8>)> {
    use std::io::Read;
    let mut h = [0u8; 14];
    s.read_exact(&mut h)?;
    let len = u32::from_le_bytes([h[6], h[7], h[8], h[9]]) as usize;
    let ty = u32::from_le_bytes([h[10], h[11], h[12], h[13]]);
    // Not the start of a message: the place in the stream is lost.
    if &h[..6] != b"i3-ipc" || len > 16 << 20 {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let mut body = vec![0; len];
    s.read_exact(&mut body)?;
    Ok((ty, body))
}

impl Tracker {
    fn connect() -> Option<Tracker> {
        use std::os::unix::net::UnixStream;
        let path = std::env::var_os("SWAYSOCK")?;
        let mut events = UnixStream::connect(&path).ok()?;
        ipc_send(&mut events, IPC_SUBSCRIBE, r#"["window","binding"]"#).ok()?;
        ipc_recv(&mut events).ok()?;
        let mut tr = Tracker { events, pid: std::process::id().to_string(), cons: Vec::new(), alive: true };
        tr.walk_tree()?;
        tr.events.set_nonblocking(true).ok()?;
        Some(tr)
    }

    /// Asks the places again: the matched windows whose place changed.
    fn refresh(&mut self, sizes: &[(Id, (u32, u32))]) -> Vec<Id> {
        let old = std::mem::take(&mut self.cons);
        if self.walk_tree().is_none() {
            self.cons = old;
            return Vec::new();
        }
        for c in self.cons.iter_mut() {
            c.1 = old.iter().find(|o| o.0 == c.0).and_then(|o| o.1);
        }
        self.matched(sizes);
        self.cons
            .iter()
            .filter_map(|c| c.1.filter(|_| !old.iter().any(|o| o.0 == c.0 && o.2 == c.2)))
            .collect()
    }

    /// Where this process's windows are now: one tree, on a connection of its own.
    fn walk_tree(&mut self) -> Option<()> {
        let path = std::env::var_os("SWAYSOCK")?;
        let mut q = std::os::unix::net::UnixStream::connect(&path).ok()?;
        ipc_send(&mut q, IPC_GET_TREE, "").ok()?;
        let (_, tree) = ipc_recv(&mut q).ok()?;
        let v = serde_json::from_slice::<serde_json::Value>(&tree).ok()?;
        self.walk(&v);
        Some(())
    }

    fn walk(&mut self, v: &serde_json::Value) {
        self.take(v);
        for key in ["nodes", "floating_nodes"] {
            if let Some(a) = v.get(key).and_then(|a| a.as_array()) {
                for n in a {
                    self.walk(n);
                }
            }
        }
    }

    /// Notes a container of this process; true when its rect changed.
    fn take(&mut self, v: &serde_json::Value) -> bool {
        if v.get("pid").and_then(|p| p.as_u64()).map(|p| p.to_string()).as_deref() != Some(self.pid.as_str()) {
            return false;
        }
        let Some(id) = v.get("id").and_then(|i| i.as_i64()) else { return false };
        let r = v.get("rect");
        let f = |k: &str| r.and_then(|r| r.get(k)).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
        let rect = (f("x"), f("y"), f("width"), f("height"));
        match self.cons.iter_mut().find(|c| c.0 == id) {
            Some(c) if c.2 == rect => false,
            Some(c) => {
                c.2 = rect;
                true
            }
            None => {
                self.cons.push((id, None, rect));
                true
            }
        }
    }

    /// Matches containers to surfaces by size (the window geometry is the
    /// whole surface).
    fn matched(&mut self, sizes: &[(Id, (u32, u32))]) {
        for c in self.cons.iter_mut() {
            if c.1.is_some_and(|id| sizes.iter().any(|(i, _)| *i == id)) {
                continue;
            }
            c.1 = sizes.iter().find(|(_, s)| (s.0 as f32, s.1 as f32) == (c.2 .2, c.2 .3)).map(|(i, _)| *i);
        }
    }

    fn origin(&self, id: Id) -> Option<(f32, f32)> {
        self.cons.iter().find(|c| c.1 == Some(id)).map(|c| (c.2 .0, c.2 .1))
    }

    fn read(&mut self, sizes: &[(Id, (u32, u32))]) -> Vec<Id> {
        let mut moved = Vec::new();
        let mut refresh = false;
        loop {
            match ipc_recv(&mut self.events) {
                Ok((ty, body)) => {
                    // A key binding that may have moved a floating window (sway
                    // sends no window event for that): ask the places again.
                    if ty == IPC_EVENT_BINDING {
                        refresh |= [&b"move"[..], b"resize", b"floating"].iter().any(|w| contains(&body, w));
                        continue;
                    }
                    if ty != IPC_EVENT_WINDOW || !contains(&body, self.pid.as_bytes()) {
                        continue;
                    }
                    let Ok(v) = serde_json::from_slice::<serde_json::Value>(&body) else { continue };
                    let Some(con) = v.get("container") else { continue };
                    if v.get("change").and_then(|c| c.as_str()) == Some("close") {
                        let id = con.get("id").and_then(|i| i.as_i64());
                        self.cons.retain(|c| Some(c.0) != id);
                        continue;
                    }
                    if self.take(con) {
                        let cid = con.get("id").and_then(|i| i.as_i64());
                        self.matched(sizes);
                        if let Some(id) = self.cons.iter().find(|c| Some(c.0) == cid).and_then(|c| c.1) {
                            moved.push(id);
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => {
                    self.alive = false;
                    break;
                }
            }
        }
        if refresh && self.alive {
            for id in self.refresh(sizes) {
                if !moved.contains(&id) {
                    moved.push(id);
                }
            }
        }
        moved
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// Lays `col` over premultiplied RGBA pixels.
fn over(px: &mut [u8], col: Color) {
    let p = col.premultiply().to_color_u8();
    let (cr, cg, cb, ca) = (p.red() as u32, p.green() as u32, p.blue() as u32, p.alpha() as u32);
    if ca == 0 {
        return;
    }
    let k = 255 - ca;
    for d in px.as_chunks_mut::<4>().0 {
        d[0] = (cr + (d[0] as u32 * k + 127) / 255) as u8;
        d[1] = (cg + (d[1] as u32 * k + 127) / 255) as u8;
        d[2] = (cb + (d[2] as u32 * k + 127) / 255) as u8;
        d[3] = (ca + (d[3] as u32 * k + 127) / 255) as u8;
    }
}

// ---------- the wallpaper copy ----------

/// The wallpaper painter lite-core registers: paints wallpaper `preset` over all
/// of the pixmap.
pub type Painter = fn(&mut Pixmap, usize);
/// The painter and the reader of the chosen preset.
type Wallpaper = (Painter, fn() -> usize);

thread_local! {
    static PAINTER: Cell<Option<Wallpaper>> = const { Cell::new(None) };
    /// The wallpaper may have changed: read the preset again.
    static RECHECK: Cell<bool> = const { Cell::new(true) };
}

/// Registers how to paint the wallpaper and which one is chosen (lite-core's
/// `theme::init` does it for every Lite app).
pub fn set_wallpaper(paint: Painter, preset: fn() -> usize) {
    PAINTER.with(|p| p.set(Some((paint, preset))));
}

/// The blurred copy is made this many times smaller than the screen: it is
/// blurred anyway, and enlarging it while baking a slice costs nothing visible.
const SHRINK: u32 = 4;
/// Slices kept per process (bar and its menu, dock, a panel and its popups).
const SLICES: usize = 6;

#[derive(PartialEq, Clone, Copy, Debug)]
struct FrostKey {
    preset: usize,
    screen: (u32, u32),
    radius: u32,
    passes: u32,
}

#[derive(PartialEq, Clone, Copy)]
struct SliceKey {
    frost: (usize, (u32, u32), u32, u32),
    kind: Kind,
    rect: [i32; 4],
    at: [i32; 2],
    radius: u32,
    scale: u32,
    generation: u64,
    color: [u8; 4],
}

#[derive(Default)]
struct Frost {
    preset: Option<usize>,
    /// The blurred wallpaper, [`SHRINK`] times smaller than the screen.
    image: Option<(FrostKey, Pixmap)>,
    slices: Vec<(SliceKey, Pixmap)>,
}

fn cache_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into())).join(".cache"));
    base.join("lite").join("glass")
}

impl Frost {
    fn key(&mut self) -> Option<FrostKey> {
        let (paint, preset) = PAINTER.with(Cell::get)?;
        let _ = paint;
        if RECHECK.with(|r| r.replace(false)) || self.preset.is_none() {
            self.preset = Some(preset());
        }
        let screen = SCREEN.with(Cell::get);
        if screen.0 == 0 || screen.1 == 0 {
            return None;
        }
        let t = theme::current();
        Some(FrostKey { preset: self.preset.unwrap_or(0), screen, radius: t.num("style.blur_radius") as u32, passes: t.num("style.blur_passes") as u32 })
    }

    /// The blurred wallpaper for `key`: in memory, else from the disk cache, else
    /// made (and written there for the other apps).
    fn image(&mut self, key: FrostKey) -> Option<&Pixmap> {
        if self.image.as_ref().is_none_or(|(k, _)| *k != key) {
            self.image = None;
            self.slices.clear();
            let (w, h) = (key.screen.0.div_ceil(SHRINK).max(1), key.screen.1.div_ceil(SHRINK).max(1));
            let file = cache_dir().join(format!("frost-v1-w{}-{}x{}-r{}-p{}.rgba", key.preset, key.screen.0, key.screen.1, key.radius, key.passes));
            let pm = match std::fs::read(&file) {
                Ok(bytes) if bytes.len() == (w * h * 4) as usize => {
                    let mut pm = Pixmap::new(w, h)?;
                    pm.data_mut().copy_from_slice(&bytes);
                    pm
                }
                _ => {
                    let (paint, _) = PAINTER.with(Cell::get)?;
                    let mut pm = Pixmap::new(w, h)?;
                    paint(&mut pm, key.preset);
                    // SwayFX's dual Kawase spreads about radius * 2^passes pixels;
                    // a Gaussian of half that, at the reduced size.
                    let sigma = (key.radius as f32 * (1u32 << key.passes.min(6)) as f32 * 0.5) / SHRINK as f32;
                    blur(&mut pm, sigma);
                    let _ = std::fs::create_dir_all(cache_dir());
                    let tmp = file.with_extension(format!("tmp{}", std::process::id()));
                    if std::fs::write(&tmp, pm.data()).is_ok() {
                        let _ = std::fs::rename(&tmp, &file);
                    }
                    pm
                }
            };
            self.image = Some((key, pm));
        }
        self.image.as_ref().map(|(_, p)| p)
    }

    fn paint(&mut self, cv: &mut Canvas, kind: Kind, r: R, radius: f32, color: Color, at: (f32, f32)) -> bool {
        let Some(key) = self.key() else { return false };
        let s = cv.scale();
        let c = color.to_color_u8();
        let sk = SliceKey {
            frost: (key.preset, key.screen, key.radius, key.passes),
            kind,
            rect: [r.0, r.1, r.2, r.3].map(|v| (v * 8.0).round() as i32),
            at: [at.0, at.1].map(|v| (v * 8.0).round() as i32),
            radius: (radius * 8.0).round() as u32,
            scale: (s * 120.0).round() as u32,
            generation: theme::generation(),
            color: [c.red(), c.green(), c.blue(), c.alpha()],
        };
        if let Some(i) = self.slices.iter().position(|(k, _)| *k == sk) {
            let (_, p) = &self.slices[i];
            cv.draw_device_pixmap(r.0, r.1, p.as_ref(), &PixmapPaint::default());
            return true;
        }
        let Some(img) = self.image(key) else { return false };
        let (dw, dh) = (((r.2 * s).round() as u32).max(1), ((r.3 * s).round() as u32).max(1));
        let Some(mut slice) = Pixmap::new(dw, dh) else { return false };
        bake(&mut slice, img, (at.0 + r.0, at.1 + r.1), s);
        let t = theme::current();
        let tint = t.color("glass.tint");
        let body = body(kind, color);
        over(slice.data_mut(), tint);
        over(slice.data_mut(), body);
        round_corners(&mut slice, radius * s);
        cv.draw_device_pixmap(r.0, r.1, slice.as_ref(), &PixmapPaint::default());
        if self.slices.len() >= SLICES {
            self.slices.remove(0);
        }
        self.slices.push((sk, slice));
        true
    }
}

thread_local! {
    /// The blurred wallpaper of each screen size [`backdrop`] painted.
    static BACKDROPS: RefCell<Vec<((usize, (u32, u32)), Pixmap)>> = const { RefCell::new(Vec::new()) };
}

/// A lock screen's blur is wide: this small is enough, and a quarter of the work.
const BACKDROP_SHRINK: u32 = 8;

/// Paints the wallpaper, blurred by `sigma` logical pixels, over a whole surface of
/// `size` (a lock screen), whatever `style.blur` says. Only the picture reduced
/// [`BACKDROP_SHRINK`] times is kept; each paint enlarges the part of it on `cv`.
pub fn backdrop(cv: &mut Canvas, size: (u32, u32), sigma: f32) {
    let Some((paint, preset)) = PAINTER.with(Cell::get) else { return };
    BACKDROPS.with(|b| {
        let mut b = b.borrow_mut();
        let i = match b.iter().position(|(k, _)| k.1 == size) {
            Some(i) => i,
            None => {
                let Some(mut pm) = Pixmap::new(size.0.div_ceil(BACKDROP_SHRINK).max(1), size.1.div_ceil(BACKDROP_SHRINK).max(1)) else { return };
                let which = preset();
                paint(&mut pm, which);
                blur(&mut pm, sigma / BACKDROP_SHRINK as f32);
                b.push(((which, size), pm));
                b.len() - 1
            }
        };
        let s = cv.scale();
        let (w, (ox, oy)) = (cv.raw_width() as usize, cv.origin());
        bake_into(cv.data_mut(), w, &b[i].1, BACKDROP_SHRINK, (ox as f32 / s, oy as f32 / s), s);
    });
}

/// Fills `out` (device pixels, `s` per logical pixel) with the part of the
/// small blurred `img` under the logical screen point `at` and on, enlarged
/// with bilinear filtering.
fn bake(out: &mut Pixmap, img: &Pixmap, at: (f32, f32), s: f32) {
    let w = out.width() as usize;
    bake_into(out.data_mut(), w, img, SHRINK, at, s);
}

/// [`bake`] into raw rows `w` pixels wide, from an `img` made `shrink` times
/// smaller than the screen.
fn bake_into(data: &mut [u8], w: usize, img: &Pixmap, shrink: u32, at: (f32, f32), s: f32) {
    let shrink = shrink as f32;
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    let src = img.data();
    let k = 1.0 / (s * shrink);
    // Source columns and weights (of 16) per output column, worked out once.
    let cols: Vec<(u32, u32, u32)> = (0..w)
        .map(|i| {
            let sx = (at.0 / shrink) + (i as f32 + 0.5) * k - 0.5;
            let f = sx.floor();
            let x0 = (f as i32).clamp(0, iw - 1) as u32;
            let x1 = (f as i32 + 1).clamp(0, iw - 1) as u32;
            (x0, x1, ((sx - f) * 16.0).round() as u32)
        })
        .collect();
    let stride = iw as usize * 4;
    // The two source rows blended first, once for the whole output row, each pixel
    // four 16-bit lanes of a word (8 bits and 4 of fraction): then two
    // multiplications make an output pixel.
    let mut mid = vec![0u64; iw as usize];
    for (j, row) in data.chunks_exact_mut(w * 4).enumerate() {
        let sy = (at.1 / shrink) + (j as f32 + 0.5) * k - 0.5;
        let f = sy.floor();
        let r0 = &src[(f as i32).clamp(0, ih - 1) as usize * stride..][..stride];
        let r1 = &src[(f as i32 + 1).clamp(0, ih - 1) as usize * stride..][..stride];
        let fy = ((sy - f) * 16.0).round() as u64;
        for ((m, a), b) in mid.iter_mut().zip(r0.as_chunks::<4>().0).zip(r1.as_chunks::<4>().0) {
            *m = lanes(*a) * (16 - fy) + lanes(*b) * fy;
        }
        for (d, &(x0, x1, fx)) in row.as_chunks_mut::<4>().0.iter_mut().zip(&cols) {
            let v = mid[x0 as usize] * (16 - fx as u64) + mid[x1 as usize] * fx as u64 + 0x0080_0080_0080_0080;
            let v = (v >> 8) & 0x00ff_00ff_00ff_00ff;
            let v = (v | v >> 8) & 0x0000_ffff_0000_ffff;
            *d = ((v | v >> 16) as u32).to_le_bytes();
        }
    }
}

/// A pixel's four bytes as the 16-bit lanes of a word.
#[inline]
fn lanes(p: [u8; 4]) -> u64 {
    let v = u32::from_le_bytes(p) as u64;
    let v = (v | v << 16) & 0x0000_ffff_0000_ffff;
    (v | v << 8) & 0x00ff_00ff_00ff_00ff
}

/// A Gaussian blur of `sigma` pixels, as three box blurs each way.
pub fn blur(pm: &mut Pixmap, sigma: f32) {
    if sigma < 0.5 {
        return;
    }
    let b = (((4.0 * sigma * sigma + 1.0).sqrt() - 1.0) / 2.0).round().max(1.0) as usize;
    let (w, h) = (pm.width() as usize, pm.height() as usize);
    let data = pm.data_mut();
    let mut line = Vec::with_capacity(w.max(h) * 4);
    for _ in 0..3 {
        for y in 0..h {
            box_line(data, y * w * 4, 4, w, b, &mut line);
        }
        for x in 0..w {
            box_line(data, x * 4, w * 4, h, b, &mut line);
        }
    }
}

/// One box blur of radius `b` along `n` pixels starting at byte `start`, `step`
/// bytes apart; edges repeat.
fn box_line(data: &mut [u8], start: usize, step: usize, n: usize, b: usize, line: &mut Vec<u8>) {
    line.clear();
    for i in 0..n {
        line.extend_from_slice(&data[start + i * step..start + i * step + 4]);
    }
    let width = (2 * b + 1) as u32;
    let last = n - 1;
    let mut sum = [0u32; 4];
    for i in 0..=2 * b {
        let p = i.saturating_sub(b).min(last) * 4;
        for c in 0..4 {
            sum[c] += line[p + c] as u32;
        }
    }
    for i in 0..n {
        let o = start + i * step;
        let add = (i + b + 1).min(last) * 4;
        let sub = i.saturating_sub(b) * 4;
        for c in 0..4 {
            data[o + c] = ((sum[c] + width / 2) / width) as u8;
            sum[c] = sum[c] + line[add + c] as u32 - line[sub + c] as u32;
        }
    }
}

/// The theme or the shell settings may have changed: true when the wallpaper
/// copy changed (then the glass areas are painted again).
pub fn reload() -> bool {
    RECHECK.with(|r| r.set(true));
    FROST.with(|f| {
        // While a glass area is painted the next paint checks again anyway.
        let Ok(mut f) = f.try_borrow_mut() else { return false };
        let old = f.image.as_ref().map(|(k, _)| *k);
        let Some(new) = f.key() else { return false };
        if old.is_some_and(|o| o != new) {
            f.image = None;
            f.slices.clear();
            true
        } else {
            false
        }
    })
}

/// Nothing on screen: check the wallpaper again on the next paint.
pub fn invalidate() {
    RECHECK.with(|r| r.set(true));
}

// ---------- SwayFX ----------

/// The sway commands that bring SwayFX in line with the theme: the blur radius
/// and passes, blur on or off for Lite's windows and layer surfaces, and the
/// windows' corners (`style.radius`) and shadow (`style.shadows`,
/// `style.shadow_strength`; only Lite's windows have SwayFX shadows enabled,
/// sway-swayfx.conf, so the color is global). SwayFX's `corner_radius` is
/// global: other programs' windows get the same corners. Empty when the
/// session does not run SwayFX.
pub fn swayfx_commands() -> Vec<String> {
    if !swayfx() {
        return Vec::new();
    }
    let t = theme::current();
    let word = |on: bool| if on { "enable" } else { "disable" };
    let state = word(mode() == Mode::Compositor);
    let mut v = vec![
        format!("blur_radius {}", t.num("style.blur_radius").round() as i32),
        format!("blur_passes {}", t.num("style.blur_passes").round() as i32),
        format!("[app_id=\"^lite-\"] blur {state}"),
    ];
    let (sigma, dy, alpha) = crate::widgets::compositor_shadow(&t);
    let color = format!("#000000{:02x}", (alpha * 255.0).round() as u8);
    v.push(format!("corner_radius {}", t.num("style.radius").round().clamp(0.0, 99.0) as i32));
    v.push(format!("shadow_blur_radius {sigma}"));
    v.push(format!("shadow_offset 0 {dy}"));
    v.push(format!("shadow_color {color}"));
    v.push(format!("shadow_inactive_color {color}"));
    for ns in LAYER_NAMESPACES {
        let state = word(blurs());
        v.push(format!("layer_effects \"{ns}\" \"blur {state}\""));
    }
    v
}

// ---------- ext-background-effect-v1 ----------

/// Binds the compositor's background effect manager, when it has one (the app
/// runtime calls it).
pub fn bind<A: App>(globals: &wayland_client::globals::GlobalList, qh: &QueueHandle<Runtime<A>>) {
    if let Ok(m) = globals.bind::<ExtBackgroundEffectManagerV1, _, _>(qh, 1..=1, ()) {
        MANAGER.with(|g| *g.borrow_mut() = Some(m));
    }
}

/// Sets the areas of surface `id` that the compositor blurs (surface
/// coordinates; rounded corners as a staircase of rectangles), applied with the
/// next commit. Does nothing without the protocol or with glass off; an empty
/// list removes the effect.
pub fn set_region<A: App>(cx: &mut Cx<A>, id: Id, areas: &[(R, f32)]) {
    let on = PROTOCOL_BLUR.with(Cell::get) && mode() == Mode::Compositor;
    let Some(mgr) = MANAGER.with(|m| m.borrow().clone()) else { return };
    let qh = cx.qh.clone();
    let Some(wl) = cx.win(id).map(|w| w.ui.wl.clone()) else { return };
    let effect = EFFECTS.with(|e| {
        let mut e = e.borrow_mut();
        if let Some((_, fx)) = e.iter().find(|(i, _)| *i == id) {
            return fx.clone();
        }
        let fx = mgr.get_background_effect(&wl, &qh, ());
        e.push((id, fx.clone()));
        fx
    });
    if !on || areas.is_empty() {
        effect.set_blur_region(None);
        return;
    }
    let region: WlRegion = cx.compositor().create_region(&qh, ());
    for &(r, radius) in areas {
        for (x, y, w, h) in staircase(r, radius) {
            region.add(x, y, w, h);
        }
    }
    effect.set_blur_region(Some(&region));
    region.destroy();
}

/// Forgets the effect object of a surface that is destroyed.
pub fn forget(id: Id) {
    EFFECTS.with(|e| {
        let mut e = e.borrow_mut();
        if let Some(i) = e.iter().position(|(x, _)| *x == id) {
            let (_, fx) = e.remove(i);
            fx.destroy();
        }
    });
}

/// A rounded rectangle as whole-pixel rectangles: the middle, and a few rows per
/// corner band.
fn staircase(r: R, radius: f32) -> Vec<(i32, i32, i32, i32)> {
    let (x, y, w, h) = (r.0.round() as i32, r.1.round() as i32, r.2.round() as i32, r.3.round() as i32);
    let rad = (radius.round() as i32).min(w / 2).min(h / 2).max(0);
    if rad == 0 {
        return vec![(x, y, w, h)];
    }
    let mut v = vec![(x, y + rad, w, h - 2 * rad)];
    let steps = rad.clamp(1, 4);
    for k in 0..steps {
        let y0 = rad * k / steps;
        let y1 = rad * (k + 1) / steps;
        // Inset at the band's lower edge (the circle at its widest there).
        let dy = (rad - y1) as f32;
        let inset = rad - ((rad * rad) as f32 - dy * dy).max(0.0).sqrt().round() as i32;
        v.push((x + inset, y + y0, w - 2 * inset, y1 - y0));
        v.push((x + inset, y + h - y1, w - 2 * inset, y1 - y0));
    }
    v
}

impl<A: App> Dispatch<ExtBackgroundEffectManagerV1, ()> for Runtime<A> {
    fn event(_: &mut Self, _: &ExtBackgroundEffectManagerV1, event: ext_background_effect_manager_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let ext_background_effect_manager_v1::Event::Capabilities { flags } = event {
            let blur = flags.into_result().is_ok_and(|f| f.contains(ext_background_effect_manager_v1::Capability::Blur));
            PROTOCOL_BLUR.with(|b| b.set(blur));
        }
    }
}

impl<A: App> Dispatch<ExtBackgroundEffectSurfaceV1, ()> for Runtime<A> {
    fn event(_: &mut Self, _: &ExtBackgroundEffectSurfaceV1, _: <ExtBackgroundEffectSurfaceV1 as wayland_client::Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    /// sway-swayfx.conf starts SwayFX with what lite-bar sends for the default
    /// theme: corners and the card's shadow.
    #[test]
    fn swayfx_conf_matches_the_default_card() {
        let conf = include_str!("../../session/sway-swayfx.conf");
        let t = theme::current();
        let (sigma, dy, alpha) = crate::widgets::compositor_shadow(&t);
        let color = format!("#000000{:02x}", (alpha * 255.0).round() as u8);
        for line in [
            format!("corner_radius {}", t.num("style.radius").round() as i32),
            format!("shadow_blur_radius {sigma}"),
            format!("shadow_offset 0 {dy}"),
            format!("shadow_color {color}"),
            format!("shadow_inactive_color {color}"),
        ] {
            assert!(conf.lines().any(|l| l == line), "{line}");
        }
    }

    #[test]
    fn staircase_covers_the_middle_and_narrows_at_corners() {
        let v = staircase((0.0, 0.0, 100.0, 40.0), 12.0);
        assert_eq!(v[0], (0, 12, 100, 16));
        let top = v[1];
        assert!(top.0 > 0 && top.2 < 100 && top.1 == 0);
        assert!(staircase((0.0, 0.0, 10.0, 10.0), 0.0) == vec![(0, 0, 10, 10)]);
    }

    #[test]
    fn blur_keeps_a_flat_color_and_spreads_an_edge() {
        let mut p = Pixmap::new(32, 8).unwrap();
        p.fill(Color::from_rgba8(40, 80, 120, 255));
        blur(&mut p, 3.0);
        assert_eq!(&p.data()[..4], &[40, 80, 120, 255]);
        let mut q = Pixmap::new(32, 1).unwrap();
        for (i, px) in q.data_mut().as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let v = if i < 16 { 0 } else { 255 };
            px.copy_from_slice(&[v, v, v, 255]);
        }
        blur(&mut q, 2.0);
        let mid = q.data()[15 * 4];
        assert!(mid > 40 && mid < 215, "{mid}");
    }

    #[test]
    fn bake_blends_like_the_exact_filter() {
        let mut img = Pixmap::new(16, 12).unwrap();
        for (i, b) in img.data_mut().iter_mut().enumerate() {
            *b = if i % 4 == 3 { 255 } else { (i * 37 % 251) as u8 };
        }
        for (s, at) in [(1.0, (3.0, 5.0)), (1.5, (0.0, 0.0)), (2.0, (20.0, 9.0))] {
            let (w, h) = (40usize, 30usize);
            let mut out = vec![0u8; w * h * 4];
            bake_into(&mut out, w, &img, SHRINK, at, s);
            let px = |x: i32, y: i32, c: usize| img.data()[(y.clamp(0, 11) * 16 + x.clamp(0, 15)) as usize * 4 + c] as f32;
            for (i, v) in out.iter().enumerate() {
                let (x, y, c) = ((i / 4 % w) as f32, (i / 4 / w) as f32, i % 4);
                let sx = (at.0 + (x + 0.5) / s) / SHRINK as f32 - 0.5;
                let sy = (at.1 + (y + 0.5) / s) / SHRINK as f32 - 0.5;
                let (x0, y0) = (sx.floor(), sy.floor());
                let (fx, fy) = (sx - x0, sy - y0);
                let at = |dx: i32, dy: i32| px(x0 as i32 + dx, y0 as i32 + dy, c);
                let want = (at(0, 0) * (1.0 - fx) + at(1, 0) * fx) * (1.0 - fy) + (at(0, 1) * (1.0 - fx) + at(1, 1) * fx) * fy;
                // The weights are steps of a sixteenth.
                assert!((want - *v as f32).abs() <= if s == 1.5 { 16.0 } else { 1.0 }, "{want} {v} at scale {s}");
            }
        }
    }

    #[test]
    fn bake_copies_the_part_under_the_area() {
        let mut img = Pixmap::new(4, 4).unwrap();
        for (i, px) in img.data_mut().as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let v = (i % 4) as u8 * 60;
            px.copy_from_slice(&[v, v, v, 255]);
        }
        let mut out = Pixmap::new(4, 2).unwrap();
        bake(&mut out, &img, (0.0, 0.0), 1.0);
        // Enlarged 4 times: the left edge stays on the first column's value.
        assert_eq!(out.data()[0], 0);
        assert_eq!(out.data()[3], 255);
    }

    #[test]
    fn a_menu_softens_what_is_under_it() {
        // Stripes of 2 pixels, as letters under a menu.
        let mut pm = Pixmap::new(80, 60).unwrap();
        for (i, p) in pm.data_mut().chunks_exact_mut(4).enumerate() {
            p.copy_from_slice(if i % 80 % 4 < 2 { &[0, 0, 0, 255] } else { &[255, 255, 255, 255] });
        }
        let mut cv = Canvas::new(pm.as_mut(), 0, 0, 80, 60);
        soften(&mut cv, (8.0, 8.0, 64.0, 44.0), 6.0, 8.0);
        let red = |x: usize, y: usize| pm.data()[(y * 80 + x) * 4];
        // Inside: an even grey; outside: the stripes as they were.
        assert!((100..=155).contains(&red(40, 30)) && (100..=155).contains(&red(42, 30)), "{} {}", red(40, 30), red(42, 30));
        assert_eq!((red(0, 30), red(2, 30)), (0, 255));
    }

    #[test]
    fn a_clear_surface_stays_clear() {
        let mut pm = Pixmap::new(40, 40).unwrap();
        let mut cv = Canvas::new(pm.as_mut(), 0, 0, 40, 40);
        soften(&mut cv, (0.0, 0.0, 40.0, 40.0), 8.0, 8.0);
        assert!(pm.data().iter().all(|&b| b == 0));
    }
}
