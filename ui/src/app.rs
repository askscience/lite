//! A ready event loop for Lite apps.
//!
//! An app implements [`App`] and hands it to [`run`]. The runtime binds the Wayland
//! globals, creates layer surfaces ([`Cx::create`]) and ordinary windows
//! ([`Cx::open_window`]) on request, routes pointer and
//! keyboard input to the app, repaints only damaged areas, paces animations on frame
//! callbacks and listens on the app's message socket ([`send`]), so the app itself
//! only paints and reacts.
//!
//! ```no_run
//! use lite_ui::app::{self, App, Cx, Id, LayerSpec};
//! use lite_ui::Canvas;
//!
//! struct Hello;
//! impl App for Hello {
//!     fn paint(&mut self, _id: Id, cv: &mut Canvas) {
//!         let (w, h) = (cv.width() as f32, cv.height() as f32);
//!         lite_ui::canvas::fill_rect(cv, 0.0, 0.0, w, h, lite_ui::rgba(20, 30, 50, 1.0));
//!     }
//! }
//! app::run("hello", |cx: &mut Cx<Hello>| {
//!     cx.create(LayerSpec::bar(30));
//!     Hello
//! });
//! ```

use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixDatagram;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use rustix::event::{poll, PollFd, PollFlags};
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_keyboard::{self, WlKeyboard};
use wayland_client::protocol::wl_pointer::{self, WlPointer};
use wayland_client::protocol::wl_touch::{self, WlTouch};
use wayland_client::protocol::wl_region::WlRegion;
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::protocol::wl_seat::{self, WlSeat};
use wayland_client::protocol::wl_output::{self, WlOutput};
use wayland_client::protocol::wl_shm::WlShm;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::{self, WpCursorShapeDeviceV1};
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_manager_v1::WpCursorShapeManagerV1;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::{self, WpFractionalScaleV1};
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;
pub use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::Layer;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::ZwlrLayerShellV1;
pub use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::{Anchor, KeyboardInteractivity};
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::{self, ZwlrLayerSurfaceV1};
use wayland_protocols::ext::session_lock::v1::client::ext_session_lock_surface_v1::ExtSessionLockSurfaceV1;
use wayland_protocols::xdg::shell::client::{
    xdg_surface::{self, XdgSurface},
    xdg_toplevel::{self, XdgToplevel},
    xdg_wm_base::{self, XdgWmBase},
};

use crate::chrome::{self, Control, MenuEntry};
use crate::geom::R;
use crate::keys::{Key, Keymap};
use crate::surface::{AlphaManager, AlphaSurface, BufFlag, FrameFlag, PoolData, Surface, Ui};
use crate::Canvas;

/// Linux input button codes.
pub const BTN_LEFT: u32 = 0x110;
pub const BTN_RIGHT: u32 = 0x111;
pub const BTN_MIDDLE: u32 = 0x112;

/// A surface of the app, as returned by [`Cx::create`].
pub type Id = usize;

/// Whether `LITE_UI_TRACE_INPUT` is set: the runtime then prints every pointer
/// event it gets and what it did with it, and apps print what a click did
/// ([`trace_input`]), for the click tests (`scripts/click-test.py`).
pub fn tracing_input() -> bool {
    static T: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *T.get_or_init(|| std::env::var_os("LITE_UI_TRACE_INPUT").is_some())
}

/// Prints `what` on stderr when input tracing is on (`LITE_UI_TRACE_INPUT`):
/// an app tells the click tests that a click acted (`acted <what>`). The same goes into
/// `LITE_UI_TRACE`, where the explorer sees which control a press really reached.
pub fn trace_input(what: std::fmt::Arguments) {
    if crate::trace::on() {
        crate::trace::line(|| serde_json::json!({ "t": "input", "what": what.to_string() }));
    }
    if tracing_input() {
        eprintln!("lite-ui input: {what}");
    }
}

/// How a layer surface sits on the output.
#[derive(Clone, Copy, Debug)]
pub struct LayerSpec {
    pub layer: Layer,
    pub namespace: &'static str,
    pub anchor: Anchor,
    /// 0 means "stretch between the anchored edges".
    pub size: (u32, u32),
    /// Space kept free for this surface; -1 ignores other surfaces' zones.
    pub exclusive: i32,
    /// top, right, bottom, left.
    pub margin: (i32, i32, i32, i32),
    pub keyboard: KeyboardInteractivity,
}

impl LayerSpec {
    /// A full-screen surface below the windows.
    pub fn background(namespace: &'static str) -> LayerSpec {
        LayerSpec {
            layer: Layer::Background,
            namespace,
            anchor: Anchor::all(),
            size: (0, 0),
            exclusive: -1,
            margin: (0, 0, 0, 0),
            keyboard: KeyboardInteractivity::None,
        }
    }

    /// A strip along the top edge that keeps its height free of windows.
    pub fn bar(height: u32) -> LayerSpec {
        LayerSpec {
            layer: Layer::Top,
            namespace: "lite-bar",
            anchor: Anchor::Top | Anchor::Left | Anchor::Right,
            size: (0, height),
            exclusive: height as i32,
            margin: (0, 0, 0, 0),
            keyboard: KeyboardInteractivity::None,
        }
    }

    /// A full-screen surface above everything that takes the keyboard, starting
    /// `top` pixels down (so a bar above stays visible and clickable).
    pub fn overlay(namespace: &'static str, top: i32) -> LayerSpec {
        LayerSpec {
            layer: Layer::Overlay,
            namespace,
            anchor: Anchor::all(),
            size: (0, 0),
            exclusive: -1,
            margin: (top, 0, 0, 0),
            keyboard: KeyboardInteractivity::Exclusive,
        }
    }
}

/// An ordinary window: what the window manager places, moves and closes.
#[derive(Clone, Debug)]
pub struct WindowSpec {
    /// The Wayland app id (also the `.desktop` file name), e.g. `lite-calculator`.
    pub app_id: &'static str,
    pub title: String,
    /// The size the window opens at, without its shadow.
    pub size: (u32, u32),
    pub min_size: (u32, u32),
}

/// The space around a window's card, where its shadow falls. Window apps never see
/// it: their canvas, pointer and sizes all start at the card's corner.
pub const FRAME: u32 = crate::widgets::CARD_MARGIN as u32;

/// The same around a window with a menu's wide shadow ([`Cx::soft_shadow`]).
const SOFT_FRAME: u32 = crate::hudmenu::ROOM;

impl WindowRole {
    /// The space around the card, inside the window geometry: [`FRAME`], none in
    /// full screen or tiled (the gaps between tiles are the compositor's). sway (1.10
    /// and later) clips a window to its geometry, so a shadow left outside it would
    /// be cut and only its part under the rounded corners would show, as square
    /// corners: the geometry holds the shadow, and the input region leaves it to
    /// what is under it.
    fn margin(&self) -> u32 {
        if self.fullscreen || self.tiled {
            0
        } else {
            match window_frame() {
                0 => 0,
                _ if self.soft => SOFT_FRAME,
                m => m,
            }
        }
    }
}

/// The shadow margin of a floating window: [`FRAME`], or none where the
/// compositor draws the window's corners and shadow itself (SwayFX started by
/// lite-session, [`crate::glass::compositor_frames`]). SwayFX blurs and dims the
/// whole window geometry, so a shadow drawn by the window would turn into a
/// blurred square box around it.
pub fn window_frame() -> u32 {
    if crate::glass::compositor_frames() {
        0
    } else {
        FRAME
    }
}

/// Gap kept between a window that chose its own size and the edges of the usable area.
const BOUNDS_GAP: u32 = 8;

/// One side of a window that picks its own size, kept inside the usable area
/// with a small gap: `want` and `bound` hold card and shadow, `edge` is a bar's
/// height kept free on both sides (sway centers a new floating window on the
/// whole output).
fn fit_side(want: u32, bound: u32, edge: u32) -> u32 {
    let keep = 2 * (BOUNDS_GAP + edge);
    if bound > keep {
        want.min(bound - keep)
    } else {
        want
    }
}

/// The outer size (card and shadow) a window asking for `want` gets on an
/// output of `screen` logical pixels: the rule lite-ui windows follow, for a
/// window another toolkit owns (lite-browser's Qt window).
pub fn fit_window(want: (u32, u32), screen: (u32, u32)) -> (u32, u32) {
    (fit_side(want.0, screen.0, 0), fit_side(want.1, screen.1, reserve_top()))
}

/// Height of the top bar windows must not slide under (env `LITE_UI_RESERVE_TOP`, px).
fn reserve_top() -> u32 {
    static RESERVE: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *RESERVE.get_or_init(|| std::env::var("LITE_UI_RESERVE_TOP").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(0))
}

/// What the output reported: its current mode in pixels and its scale.
#[derive(Default, Clone, Copy)]
struct Screen {
    mode: (u32, u32),
    scale: u32,
}

impl Screen {
    /// Size in logical pixels; (0, 0) while unknown.
    fn logical(self) -> (u32, u32) {
        let k = self.scale.max(1);
        (self.mode.0 / k, self.mode.1 / k)
    }
}

impl<A: App> Dispatch<WlOutput, ()> for Runtime<A> {
    fn event(rt: &mut Self, o: &WlOutput, event: wl_output::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_output::Event::Name { name } = event {
            return rt.cx.outputs.named(o, name);
        }
        if !rt.cx.outputs.is_first(o) {
            return;
        }
        match event {
            wl_output::Event::Mode { flags: WEnum::Value(f), width, height, .. } if f.contains(wl_output::Mode::Current) => {
                rt.cx.screen.mode = (width.max(0) as u32, height.max(0) as u32);
            }
            wl_output::Event::Scale { factor } => rt.cx.screen.scale = factor.max(1) as u32,
            _ => return,
        }
        rt.screen_changed();
    }
}

impl<A: App> Cx<A> {
    /// The screen's size in logical pixels: as the compositor says it (right at
    /// fractional scales too), else worked out from the mode and the integer scale;
    /// (0, 0) while unknown.
    pub fn screen_size(&self) -> (u32, u32) {
        if self.outputs.logical != (0, 0) {
            self.outputs.logical
        } else {
            self.screen.logical()
        }
    }

    pub(crate) fn registry(&self) -> Option<WlRegistry> {
        self.registry.clone()
    }
}

impl<A: App> Runtime<A> {
    /// Another text size lays every surface out again, as another window size does.
    fn text_resized(&mut self) {
        for id in 0..self.cx.wins.len() {
            if let Some((w, h)) = self.cx.win(id).filter(|w| w.configured).map(|w| w.size()) {
                self.cx.mark(id);
                self.with(|app, cx| app.configured(cx, id, w, h));
            }
        }
    }

    /// The screen got another size or scale.
    pub(crate) fn screen_changed(&mut self) {
        let size = self.cx.screen_size();
        crate::glass::set_screen(size);
        if size != (0, 0) && std::mem::replace(&mut self.cx.told_screen, size) != size {
            self.with(|app, cx| app.screen_changed(cx));
        }
    }
}

/// The xdg part of a window.
pub struct WindowRole {
    pub xdg: XdgSurface,
    pub top: XdgToplevel,
    /// Size from the last toplevel configure (0: the app's choice).
    pending: (u32, u32),
    /// Largest size the compositor suggests (configure_bounds: the usable area of
    /// the output, without bars and docks); (0, 0) when unknown.
    bounds: (u32, u32),
    size: (u32, u32),
    /// Scratch pixels for the damaged part of the card, kept between frames.
    buf: Vec<u8>,
    /// Full screen, as the compositor last configured it.
    fullscreen: bool,
    /// Tiled by the compositor: the card is the size it gives.
    tiled: bool,
    /// A dialog of the desktop: the wide soft shadow of a menu instead of a window's.
    soft: bool,
    /// The axes that cannot change: the window opens at its smallest size there.
    fixed: (bool, bool),
    /// The pointer is pulling an edge, as the compositor last configured it.
    resizing: bool,
    /// It was, and the size it ended with is not taken yet: the word that it ended
    /// may come with an older size.
    pulled: bool,
    /// Asked the compositor whether the pointer went on ([`Settle`]), and how often.
    asking: bool,
    asked: u8,
    /// It did: another size came since.
    again: bool,
    /// The full-screen (or tiled) state changed since the last surface configure: the
    /// app hears of it through [`App::configured`] even when the size stayed.
    full_changed: bool,
    /// The center of the header row that holds the window controls (`None`: none).
    controls: Option<f32>,
    /// The control under the pointer, and the one a press started on.
    ctl_hover: Option<Control>,
    ctl_press: Option<Control>,
}

/// A surface of the app and its drawing state: a layer surface (`layer`) or an
/// ordinary window (`window`).
pub struct Win {
    pub ui: Surface,
    pub layer: Option<ZwlrLayerSurfaceV1>,
    pub window: Option<WindowRole>,
    /// The lock surface of one output ([`crate::lock`]).
    pub lock: Option<ExtSessionLockSurfaceV1>,
    pub configured: bool,
    /// A window that just opened fades in: how far it is.
    pub(crate) enter: Option<crate::anim::Anim>,
    /// The compositor's preferred (fractional) scale for this surface.
    pub(crate) frac: Option<WpFractionalScaleV1>,
    /// The tones it is painted in ([`Cx::set_tint`]).
    pub(crate) tint: Option<crate::tint::Tint>,
}

impl Win {
    /// The layer surface. Panics for a window: only layer apps call it.
    pub fn layer(&self) -> &ZwlrLayerSurfaceV1 {
        self.layer.as_ref().expect("not a layer surface")
    }

    /// The size the app works with: the card's for a window, else the surface's.
    pub fn size(&self) -> (u32, u32) {
        match &self.window {
            Some(r) => r.size,
            None => self.ui.size(),
        }
    }
}

/// Pointer input on one of the app's surfaces, in surface coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pointer {
    Enter { x: f32, y: f32 },
    Leave,
    Motion { x: f32, y: f32 },
    Press { button: u32, x: f32, y: f32 },
    Release { button: u32, x: f32, y: f32 },
    /// Vertical wheel or touchpad scroll, in surface pixels (positive: down).
    Scroll { dy: f32 },
}

/// What the runtime gives the app: its surfaces and the Wayland objects.
pub struct Cx<A: App> {
    pub qh: QueueHandle<Runtime<A>>,
    pub shm: WlShm,
    compositor: WlCompositor,
    layer_shell: Option<ZwlrLayerShellV1>,
    wm: Option<XdgWmBase>,
    seat: WlSeat,
    serial: u32,
    touch: Option<WlTouch>,
    fingers: crate::touch::Touch,
    /// The surface the finger came down on.
    finger_on: Id,
    cursor_mgr: Option<WpCursorShapeManagerV1>,
    alpha_mgr: Option<AlphaManager>,
    /// HiDPI: fractional scales through a viewport; else integer buffer scales.
    frac_mgr: Option<WpFractionalScaleManagerV1>,
    viewporter: Option<WpViewporter>,
    cursor_dev: Option<WpCursorShapeDeviceV1>,
    pointer: Option<WlPointer>,
    keyboard: Option<WlKeyboard>,
    wins: Vec<Option<Win>>,
    /// What the first output reported.
    screen: Screen,
    /// The screen size the app last heard of ([`App::screen_changed`]).
    told_screen: (u32, u32),
    registry: Option<WlRegistry>,
    /// The outputs as they come and go ([`crate::outputs`]).
    pub(crate) outputs: crate::outputs::Outputs,
    keymap: Keymap,
    pointer_on: Option<Id>,
    /// The surface the mouse itself is on and where. The compositor says so once, when it
    /// enters; a finger moves `pointer_on` away in the meantime.
    mouse_on: Option<(Id, f32, f32)>,
    px: f32,
    py: f32,
    quit: bool,
    /// The surface with the keyboard focus.
    pub(crate) keyboard_on: Option<Id>,
    /// The window that had the keyboard last (the window menu's window, even
    /// while the bar's menu holds the keyboard).
    last_window: Option<Id>,
    /// Key repeat as the compositor gives it: rate (keys a second) and delay (ms).
    repeat: (i32, i32),
    /// The key held down for repeating (raw code) and when it next repeats.
    held: Option<(u32, Instant)>,
    /// The places taken by [`App::key_place`], down now.
    places: Vec<u32>,
    /// A move asked for on a press ([`Cx::begin_move`]): the window, the press's
    /// serial and where it was. It starts once the pointer has moved a little.
    move_pending: Option<(Id, u32, f32, f32)>,
    /// Files dragged over and out of the windows.
    pub(crate) dnd: crate::dnd::Dnd,
    /// The session lock ([`crate::lock`]).
    pub(crate) lock: crate::lock::Lock,
    /// The window that keeps the screen on ([`crate::awake`]).
    pub(crate) awake: crate::awake::Awake,
    /// Who follows the window menu, while somebody does ([`chrome`]).
    /// Who follows the window's menus: the bar at the top, the Touch Bar.
    menu_watch: Vec<MenuWatch>,
    /// The programs that follow the window's tone ([`crate::tone`]).
    tone_watch: crate::tone::Watchers,
    /// The windows' edges ([`crate::edges`]).
    pub(crate) edges: crate::edges::Edges,
    /// Where one writes, on a phone ([`crate::written`]).
    pub(crate) written: crate::written::Written,
    /// The keyboard moving from control to control ([`crate::nav`]).
    pub(crate) nav: crate::nav::Nav,
    /// The surfaces whose controls the trace is waiting for, a bit each ([`crate::trace`]).
    trace_asked: u64,
}

/// The program that shows the focused window's menus: it gets them again when
/// they change.
struct MenuWatch {
    to: String,
    /// What it was sent last.
    sent: String,
    /// When to look again (something happened since).
    due: Option<Instant>,
}

/// How far the pointer moves with a button held on a window's header before
/// the window moves with it: a click there stays a click.
const MOVE_SLOP: f32 = 4.0;

impl<A: App> Cx<A> {
    /// Window surfaces and their sizes (logical), for [`crate::glass`].
    pub(crate) fn window_sizes(&self) -> Vec<(Id, (u32, u32))> {
        self.wins.iter().enumerate().filter_map(|(i, w)| w.as_ref().filter(|w| w.window.is_some()).map(|w| (i, w.ui.size()))).collect()
    }

    /// The compositor global (regions for [`crate::glass`]).
    pub(crate) fn compositor(&self) -> &WlCompositor {
        &self.compositor
    }

    pub(crate) fn seat(&self) -> &WlSeat {
        &self.seat
    }

    /// The serial of the last press or key, which the compositor wants for a drag.
    pub(crate) fn press_serial(&self) -> u32 {
        self.serial
    }

    pub(crate) fn surface(&self, id: Id) -> Option<WlSurface> {
        self.wins.get(id).and_then(Option::as_ref).map(|w| w.ui.wl.clone())
    }

    /// Creates a layer surface. It is painted once the compositor has sized it.
    pub fn create(&mut self, spec: LayerSpec) -> Id {
        self.create_on(spec, None)
    }

    /// The lowest number no surface has.
    fn free_id(&self) -> Id {
        (0..).find(|&i| self.wins.get(i).is_none_or(Option::is_none) && !self.outputs.reserved(i)).expect("a number")
    }

    /// Creates a layer surface on `output` (`None`: the compositor's choice).
    pub(crate) fn create_on(&mut self, spec: LayerSpec, output: Option<&WlOutput>) -> Id {
        let id = self.free_id();
        self.create_at(id, spec, output)
    }

    pub(crate) fn create_at(&mut self, id: Id, spec: LayerSpec, output: Option<&WlOutput>) -> Id {
        let (wl, ui, frac) = self.new_surface(id);
        let ls = self.layer_shell.as_ref().expect("the compositor has no wlr-layer-shell").get_layer_surface(&wl, output, spec.layer, spec.namespace.into(), &self.qh, id);
        ls.set_anchor(spec.anchor);
        ls.set_size(spec.size.0, spec.size.1);
        ls.set_exclusive_zone(spec.exclusive);
        let (t, r, b, l) = spec.margin;
        ls.set_margin(t, r, b, l);
        ls.set_keyboard_interactivity(spec.keyboard);
        wl.commit();
        self.put(id, Win { ui, layer: Some(ls), window: None, lock: None, configured: false, enter: None, frac, tint: None })
    }

    /// Window `id`, just opened, is a dialog of the desktop: it stands on the wide soft
    /// shadow of a menu.
    pub fn soft_shadow(&mut self, id: Id) {
        if let Some(role) = self.win(id).and_then(|w| w.window.as_mut()) {
            role.soft = true;
        }
    }

    /// Opens an ordinary window. It is drawn as the theme's card (rounded corners,
    /// shadow); the app paints its inside, painted once the window manager sized it.
    pub fn open_window(&mut self, spec: WindowSpec) -> Id {
        let id = self.free_id();
        let (wl, ui, frac) = self.new_surface(id);
        let wm = self.wm.as_ref().expect("the compositor has no xdg-shell");
        let xdg = wm.get_xdg_surface(&wl, &self.qh, id);
        let top = xdg.get_toplevel(&self.qh, id);
        top.set_app_id(spec.app_id.into());
        top.set_title(spec.title);
        // The window geometry includes the shadow around the card (WindowRole::margin).
        let m = window_frame();
        top.set_min_size((spec.min_size.0 + 2 * m) as i32, (spec.min_size.1 + 2 * m) as i32);
        wl.commit();
        let role = WindowRole { xdg, top, pending: (0, 0), bounds: (0, 0), size: spec.size, buf: Vec::new(), fullscreen: false, tiled: false, soft: false, resizing: false, pulled: false, asking: false, asked: 0, again: false, fixed: (spec.size.0 <= spec.min_size.0, spec.size.1 <= spec.min_size.1), full_changed: false, controls: None, ctl_hover: None, ctl_press: None };
        self.put(id, Win { ui, layer: None, window: Some(role), lock: None, configured: false, enter: None, frac, tint: None })
    }

    /// A new wl_surface with its drawing state, at the output's scale until the
    /// compositor says which scale it prefers for it.
    fn new_surface(&mut self, id: Id) -> (WlSurface, Surface, Option<WpFractionalScaleV1>) {
        let wl = self.compositor.create_surface(&self.qh, ());
        let mut ui = Surface::new(wl.clone());
        let frac = match (&self.frac_mgr, &self.viewporter) {
            (Some(fm), Some(vp)) => {
                ui.set_viewport(vp.get_viewport(&wl, &self.qh, ()));
                Some(fm.get_fractional_scale(&wl, &self.qh, id))
            }
            _ => None,
        };
        ui.set_scale(forced_scale().unwrap_or(self.screen.scale.max(1) as f32));
        (wl, ui, frac)
    }

    /// A free surface id with its new wl_surface ([`Cx::new_surface`]).
    pub(crate) fn next_surface(&mut self) -> (Id, WlSurface, Surface, Option<WpFractionalScaleV1>) {
        let id = self.free_id();
        let (wl, ui, frac) = self.new_surface(id);
        (id, wl, ui, frac)
    }

    pub(crate) fn put(&mut self, id: Id, win: Win) -> Id {
        if id >= self.wins.len() {
            self.wins.resize_with(id + 1, || None);
        }
        self.wins[id] = Some(win);
        id
    }

    /// Whether surface `id` is an ordinary window.
    pub fn is_window(&self, id: Id) -> bool {
        self.wins.get(id).and_then(Option::as_ref).is_some_and(|w| w.window.is_some())
    }

    /// Starts moving window `id` with the pointer (call it on a button press, e.g.
    /// on the window's header, which stands for a title bar). The window moves
    /// once the pointer has moved [`MOVE_SLOP`] px with the button held: a click
    /// that only rests there is not handed to the window manager (which would
    /// take the release, and with it the click).
    pub fn begin_move(&mut self, id: Id) {
        if self.is_window(id) {
            self.move_pending = Some((id, self.serial, self.px, self.py));
        }
    }

    /// Hands a pending move to the window manager once the pointer at (`x`, `y`)
    /// on surface `id` is far enough from the press.
    fn follow_move(&mut self, id: Id, x: f32, y: f32) {
        let Some((wid, serial, x0, y0)) = self.move_pending else { return };
        if wid != id || (x - x0).hypot(y - y0) < MOVE_SLOP {
            return;
        }
        self.move_pending = None;
        let seat = self.seat.clone();
        if let Some(r) = self.win(id).and_then(|w| w.window.as_ref()) {
            crate::glass::moving();
            r.top._move(&seat, serial);
        }
    }

    pub fn set_title(&mut self, id: Id, title: &str) {
        if let Some(r) = self.win(id).and_then(|w| w.window.as_ref()) {
            r.top.set_title(title.into());
        }
    }

    /// Shows the window controls (Close, Full screen; [`chrome`]) on window `id`'s
    /// header row centered at `cy` (window coordinates), or hides them (`None`).
    /// The app starts its own header [`chrome::INSET`] px from the left edge.
    pub fn set_window_controls(&mut self, id: Id, cy: Option<f32>) {
        let Some(r) = self.win(id).and_then(|w| w.window.as_mut()) else { return };
        if r.controls == cy {
            return;
        }
        let (old, w) = (std::mem::replace(&mut r.controls, cy), r.size.0 as f32);
        r.ctl_hover = None;
        r.ctl_press = None;
        for y in [old, cy].into_iter().flatten() {
            self.mark_area(id, chrome::area(w, y));
        }
    }

    /// Gives window `id` the tones of `tint` ([`crate::tint`]), or the theme's own
    /// (`None`): its page, its buttons and every control painted on it. It is painted
    /// again when they change. An app sets the tint of what it shows (a cover, a
    /// calendar) or its own, and nothing else; code that needs the tones outside
    /// [`App::paint`] wears them itself ([`crate::theme::wear`]).
    pub fn set_tint(&mut self, id: Id, tint: Option<crate::tint::Tint>) {
        if let Some(w) = self.win(id).filter(|w| w.tint != tint) {
            w.tint = tint;
            w.ui.invalidate_all();
        }
    }

    /// The tint of window `id`.
    pub fn tint(&self, id: Id) -> Option<crate::tint::Tint> {
        self.wins.get(id).and_then(Option::as_ref).and_then(|w| w.tint)
    }

    /// Whether window `id` is full screen (as the compositor configured it).
    pub fn is_fullscreen(&self, id: Id) -> bool {
        self.wins.get(id).and_then(Option::as_ref).and_then(|w| w.window.as_ref()).is_some_and(|r| r.fullscreen)
    }

    /// The shadow's margin around the card of window `id` as it is now (none
    /// tiled or in full screen): where a subsurface's positions start.
    pub fn window_margin(&self, id: Id) -> f32 {
        self.wins.get(id).and_then(Option::as_ref).and_then(|w| w.window.as_ref()).map_or(0, WindowRole::margin) as f32
    }

    /// Asks the compositor to put window `id` in full screen, or to take it out.
    /// The state changes when the compositor configures the window.
    pub fn set_fullscreen(&mut self, id: Id, on: bool) {
        if let Some(r) = self.win(id).and_then(|w| w.window.as_ref()) {
            if on {
                r.top.set_fullscreen(None);
            } else {
                r.top.unset_fullscreen();
            }
        }
    }

    pub fn win(&mut self, id: Id) -> Option<&mut Win> {
        self.wins.get_mut(id).and_then(Option::as_mut)
    }

    pub fn exists(&self, id: Id) -> bool {
        self.wins.get(id).is_some_and(Option::is_some)
    }

    pub fn destroy(&mut self, id: Id) {
        self.forget_awake(id);
        self.outputs.forget(id);
        if let Some(w) = self.wins.get_mut(id).and_then(Option::take) {
            crate::glass::forget(id);
            if let Some(f) = w.frac {
                f.destroy();
            }
            if let Some(l) = w.layer {
                l.destroy();
            }
            if let Some(l) = w.lock {
                l.destroy();
            }
            if let Some(r) = w.window {
                r.top.destroy();
                r.xdg.destroy();
            }
            w.ui.destroy();
        }
        if self.pointer_on == Some(id) {
            self.pointer_on = None;
        }
        if self.mouse_on.is_some_and(|m| m.0 == id) {
            self.mouse_on = None;
        }
        if self.keyboard_on == Some(id) {
            self.keyboard_on = None;
            self.held = None;
        }
        if self.last_window == Some(id) {
            self.last_window = None;
        }
    }

    /// Repaints all of surface `id` on the next frame.
    pub fn mark(&mut self, id: Id) {
        if let Some(w) = self.win(id) {
            w.ui.invalidate_all();
        }
    }

    /// Whether any surface is on screen (configured).
    pub fn any_shown(&self) -> bool {
        self.wins.iter().flatten().any(|w| w.configured)
    }

    /// Repaints every surface on the next frame (surfaces off screen wait until
    /// they are shown again).
    pub fn mark_all(&mut self) {
        for id in 0..self.wins.len() {
            if self.exists(id) {
                self.mark(id);
            }
        }
    }

    /// Repaints only `r` of surface `id` (a window's `r` starts at its card).
    pub fn mark_area(&mut self, id: Id, r: R) {
        if let Some(w) = self.win(id) {
            let m = w.window.as_ref().map_or(0, WindowRole::margin) as f32;
            let r = (r.0 + m, r.1 + m, r.2, r.3);
            w.ui.invalidate(r);
        }
    }

    /// The part `view` of surface `id` scrolled, or is on its way: repaints it on the next
    /// frame, moving the pixels that are there already where it can ([`crate::slide`]).
    /// The page calls [`crate::scroll::Scroll::pane`] with the same `view` while it is
    /// painted, and this with every tick: at rest it does nothing. A change of what the page
    /// shows is still [`Cx::mark_area`]. Marks for a pane that does not show (two of a narrow
    /// window have the same rectangle) cost one paint at most.
    pub fn mark_scroll(&mut self, id: Id, view: R, scroll: &crate::scroll::Scroll) {
        // The wallpaper under a window stays, the ring of the keyboard has its own place.
        let moves = !self.nav.active() && crate::glass::mode() != crate::glass::Mode::Wallpaper;
        let Some(w) = self.win(id) else { return };
        let (m, rows) = match &w.window {
            Some(role) => {
                let m = role.margin() as f32;
                let round = if role.fullscreen { 0.0 } else { crate::theme::current().num("style.radius").round() + 1.0 };
                (m, (m + round, m + role.size.1 as f32 - round))
            }
            None => (0.0, (0.0, 0.0)),
        };
        w.ui.scroll(crate::slide::Mark {
            who: std::ptr::from_ref(scroll) as usize,
            view: (view.0 + m, view.1 + m, view.2, view.3),
            offset: scroll.offset(),
            running: scroll.running(),
            rows,
            moves: moves && w.window.is_some(),
        });
    }

    /// The size of surface `id` as the app sees it (a window's card).
    pub fn size(&self, id: Id) -> Option<(u32, u32)> {
        self.wins.get(id).and_then(Option::as_ref).map(Win::size)
    }

    /// The alpha-modifier global, for fades done by the compositor (none when
    /// `LITE_UI_CPU_FADE` is set or the compositor lacks it).
    pub fn alpha_manager(&self) -> Option<&AlphaManager> {
        self.alpha_mgr.as_ref()
    }

    /// What the pointer does, for the motion that may follow ([`crate::motion`]).
    pub(crate) fn stage_pointer(&mut self, id: Id, ev: Pointer) {
        let Some(w) = self.win(id) else { return };
        let m = w.window.as_ref().map_or(0, WindowRole::margin) as f32;
        let stage = &mut w.ui.stage;
        let area = match ev {
            Pointer::Press { x, y, .. } => stage.press((x + m, y + m)),
            Pointer::Release { x, y, .. } => stage.release((x + m, y + m)),
            Pointer::Motion { x, y } => {
                stage.moved((x + m, y + m));
                None
            }
            Pointer::Scroll { .. } => {
                stage.scrolled();
                None
            }
            Pointer::Leave => stage.let_go(),
            Pointer::Enter { .. } => None,
        };
        if let Some(r) = area {
            w.ui.invalidate(r);
        }
    }

    /// The surface under the pointer and the pointer position on it.
    pub fn pointer(&self) -> Option<(Id, f32, f32)> {
        self.pointer_on.map(|id| (id, self.px, self.py))
    }

    /// Stands the pointer somewhere else for events the keyboard makes.
    pub(crate) fn put_pointer(&mut self, at: Option<(Id, f32, f32)>) {
        self.pointer_on = at.map(|p| p.0).filter(|&id| self.exists(id));
        if let Some((_, x, y)) = at {
            (self.px, self.py) = (x, y);
        }
    }

    pub(crate) fn drop_move(&mut self) {
        self.move_pending = None;
    }

    /// Ctrl and Shift held now, as the last keyboard event left them (for
    /// Ctrl+click and Shift+click; a pointer event carries no modifiers).
    pub fn modifiers(&self) -> (bool, bool) {
        (self.keymap.ctrl(), self.keymap.shift())
    }

    /// Alt held now, like [`Cx::modifiers`] (for Alt+click).
    pub fn alt(&self) -> bool {
        self.keymap.alt()
    }

    /// What the key in a place (its evdev code) types on the layout in use: the letter to
    /// write on a key of [`crate::pianokeys`].
    pub fn key_at(&self, place: u32) -> Key {
        self.keymap.press(place)
    }

    /// Caps Lock is on.
    pub fn caps_lock(&self) -> bool {
        self.keymap.caps()
    }

    /// The names of the keyboard's layouts and the one in use. Empty unless
    /// [`Cx::name_layouts`] was called before the compositor sent the keymap (in
    /// the app's `init`).
    pub fn layout(&self) -> (&[String], usize) {
        self.keymap.layouts()
    }

    /// Reads the layouts' names with the keymap from now on (apps that show them).
    pub fn name_layouts(&mut self) {
        self.keymap.name_layouts();
    }

    /// Changes how layer surface `id` takes the keyboard, at once.
    ///
    /// sway 1.10 and 1.11 take the keyboard from an on-demand surface whenever a
    /// layer surface changes state, and so never leave it one when it maps: a
    /// panel that takes the keyboard when it opens is made exclusive, and on
    /// demand (or none) when it should let the keyboard go.
    pub fn set_keyboard(&mut self, id: Id, mode: KeyboardInteractivity) {
        let Some(w) = self.win(id) else { return };
        let Some(l) = w.layer.as_ref() else { return };
        l.set_keyboard_interactivity(mode);
        // Before its first configure the state goes with the first frame.
        if w.configured {
            w.ui.wl.commit();
        }
    }

    /// The surface that has the keyboard, if any.
    pub fn keyboard_focus(&self) -> Option<Id> {
        self.keyboard_on
    }

    /// Sets the part of layer surface `id` that takes the pointer (`None`: all of
    /// it). A surface drawn as a card with a shadow passes clicks on the shadow
    /// through this way. Windows get theirs from the runtime.
    pub fn set_input_region(&mut self, id: Id, r: Option<R>) {
        let (compositor, qh) = (self.compositor.clone(), self.qh.clone());
        let Some(w) = self.win(id) else { return };
        match r {
            Some(r) => {
                let region = compositor.create_region(&qh, ());
                region.add(r.0 as i32, r.1 as i32, r.2 as i32, r.3 as i32);
                w.ui.wl.set_input_region(Some(&region));
                region.destroy();
            }
            None => w.ui.wl.set_input_region(None),
        }
    }

    /// The pointer is over something that drags across (`true`) or up and down: the
    /// cursor says so until it enters another surface.
    pub fn resize_cursor(&self, across: bool) {
        use wp_cursor_shape_device_v1::Shape;
        if let Some(d) = &self.cursor_dev {
            d.set_shape(self.edges.serial(), if across { Shape::ColResize } else { Shape::RowResize });
        }
    }

    /// Shows or hides the pointer while it is over the app's surfaces (until it enters
    /// another one). Sent at once: whoever copies the screen next sees it done.
    pub fn show_pointer(&self, on: bool) {
        let serial = self.edges.serial();
        if on {
            if let Some(d) = &self.cursor_dev {
                d.set_shape(serial, wp_cursor_shape_device_v1::Shape::Default);
            }
        } else if let Some(p) = &self.pointer {
            p.set_cursor(serial, None, 0, 0);
        }
        if let Some(b) = self.pointer.as_ref().and_then(|p| wayland_client::Proxy::backend(p).upgrade()) {
            let _ = b.flush();
        }
    }

    /// Something happened that may change the window's menu: looked at soon, once
    /// for a burst, and only while somebody shows it. The runtime calls it after
    /// input and messages; an app does when its menus change by themselves.
    pub fn menu_changed(&mut self) {
        for w in self.menu_watch.iter_mut().filter(|w| w.due.is_none()) {
            w.due = Some(Instant::now() + chrome::SETTLE);
        }
    }

    /// Ends [`run`] after this loop turn.
    pub fn quit(&mut self) {
        self.quit = true;
    }
}

/// An app run by [`run`]. Only [`App::paint`] is required.
pub trait App: Sized + 'static {
    /// Paints surface `id`. The canvas may stand for a part of it only (the damaged
    /// area): drawing outside it is skipped.
    fn paint(&mut self, id: Id, cv: &mut Canvas);
    /// Surface `id` got its size (first time, or a new one). It is repainted whole.
    fn configured(&mut self, _cx: &mut Cx<Self>, _id: Id, _w: u32, _h: u32) {}
    /// The compositor closed surface `id` (output gone); it is already destroyed.
    fn closed(&mut self, _cx: &mut Cx<Self>, _id: Id) {}
    /// The output of kept surface `id` ([`Cx::keep`]) went away and the surface was
    /// made again as its spec says: what the app had set on it since (margins, a
    /// region) must be set again. [`App::configured`] follows.
    fn reopened(&mut self, _cx: &mut Cx<Self>, _id: Id) {}
    /// The screen got another size: another scale or resolution, or another output
    /// stands for it ([`Cx::screen_size`]). Surfaces that stretch get their new size
    /// by themselves; this is for an app that places things by the screen.
    fn screen_changed(&mut self, _cx: &mut Cx<Self>) {}
    /// The window manager asks window `id` to close (its close key or button). The
    /// default closes it, and ends the app when no window is left.
    fn close_requested(&mut self, cx: &mut Cx<Self>, id: Id) {
        cx.destroy(id);
        if !(0..cx.wins.len()).any(|i| cx.is_window(i)) {
            cx.quit();
        }
    }
    fn pointer(&mut self, _cx: &mut Cx<Self>, _id: Id, _ev: Pointer) {}
    fn key(&mut self, _cx: &mut Cx<Self>, _key: Key) {}
    /// A key by its place on the keyboard (its evdev code, the same on every layout), when
    /// it goes down and when it is let go: for what lasts as long as a finger, a note or a
    /// step in a game. True on the way down takes the key: it does not reach
    /// [`App::key`], does not repeat, and its release comes here, also when the keyboard
    /// goes to another window first. Nobody is asked about a release it did not take.
    fn key_place(&mut self, _cx: &mut Cx<Self>, _place: u32, _down: bool) -> bool {
        false
    }
    /// Whether a key held down repeats (at the compositor's rate and delay), as
    /// in a text editor. Off by default: a held key is one press.
    fn key_repeat(&self) -> bool {
        false
    }
    /// The same for one key: a timeline steps on while an arrow is held, but plays
    /// once for a held space bar.
    fn repeats(&self, _k: &Key) -> bool {
        self.key_repeat()
    }
    /// Surface `id` got (`true`) or lost the keyboard.
    fn focus(&mut self, _cx: &mut Cx<Self>, _id: Id, _on: bool) {}
    /// Whether files can be dragged into the app's windows ([`crate::dnd`]).
    fn takes_drops(&self) -> bool {
        false
    }
    /// Files (or a picture) are dragged over surface `id` at `at`; `None`: no more.
    /// The answer is whether letting go there does something.
    fn drag_over(&mut self, _cx: &mut Cx<Self>, _id: Id, _at: Option<(f32, f32)>, _picture: bool) -> bool {
        false
    }
    /// They were let go.
    fn dropped(&mut self, _cx: &mut Cx<Self>, _id: Id, _at: (f32, f32), _what: crate::dnd::Dropped) {}
    /// Whether the app is the session's lock screen: the runtime then locks the
    /// session as soon as the app is made ([`crate::lock`]).
    fn locks_session(&self) -> bool {
        false
    }
    /// The window that keeps the screen from locking and turning off while it
    /// shows: a film that plays ([`crate::awake`]). `None`: the usual idle times.
    fn keeps_awake(&self) -> Option<Id> {
        None
    }
    /// Whether the app wants key `k` on surface `id` for itself while the keyboard moves
    /// around ([`crate::nav`]): Tab in a text that takes tabs, every key in a terminal.
    fn own_key(&self, _id: Id, _k: &Key) -> bool {
        false
    }
    /// What surface `id` holds that lite-ui's controls did not paint, for the keyboard:
    /// the hit list the app keeps ([`crate::nav::Targets`]). Asked for only while the
    /// keyboard moves around.
    fn targets(&self, _id: Id, _out: &mut crate::nav::Targets) {}
    /// What became of the lock.
    fn session_lock(&mut self, _cx: &mut Cx<Self>, _ev: crate::lock::LockEvent) {}
    /// The keyboard layout or Caps Lock changed ([`Cx::layout`], [`Cx::caps_lock`]).
    fn keyboard_state(&mut self, _cx: &mut Cx<Self>) {}
    /// A message from another process (see [`send`]).
    fn message(&mut self, _cx: &mut Cx<Self>, _msg: &str) {}
    /// What window `id` offers to the top bar's window menu: its sections and
    /// actions ([`chrome::MenuEntry`]; built only when the bar asks). The bar
    /// adds Full screen and Close itself.
    fn window_menu(&self, _id: Id) -> Vec<MenuEntry> {
        Vec::new()
    }
    /// The entry `action` of [`App::window_menu`] was chosen in the bar.
    fn window_menu_run(&mut self, _cx: &mut Cx<Self>, _id: Id, _action: u32) {}
    /// Called once per loop turn, before painting: advance animations, mark areas.
    fn tick(&mut self, _cx: &mut Cx<Self>) {}
    /// Whether surface `id` is moving: frames are then paced by the display.
    fn animating(&self, _id: Id) -> bool {
        false
    }
    /// The longest the loop may sleep (clock, timers). `None`: until an event.
    fn wake_in(&self) -> Option<Duration> {
        None
    }
    /// Extra file descriptors to wait on (sockets, pipes).
    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        Vec::new()
    }
    /// Extra descriptor `index` (in [`App::fds`] order) is readable.
    fn fd_ready(&mut self, _cx: &mut Cx<Self>, _index: usize) {}
    /// Whether the app draws with the theme. One that does not (a wallpaper) skips
    /// the theme files entirely: an edit costs it nothing.
    fn uses_theme(&self) -> bool {
        true
    }
    /// The theme files were edited. The default repaints every surface (the theme
    /// is read again by the first one painted); an app whose look does not depend on
    /// the theme does nothing here, and one that caches drawings drops them first.
    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        cx.mark_all();
    }
}

/// The Wayland state of a running app: the app and its context.
pub struct Runtime<A: App> {
    /// Boxed: it is taken out for every call ([`Runtime::with`]), and an app is some
    /// kilobytes of fields that would be copied out and back each time.
    pub app: Option<Box<A>>,
    pub cx: Cx<A>,
}

impl<A: App> Runtime<A> {
    pub(crate) fn with<T>(&mut self, f: impl FnOnce(&mut A, &mut Cx<A>) -> T) -> Option<T> {
        let mut app = self.app.take()?;
        let r = f(&mut app, &mut self.cx);
        self.app = Some(app);
        Some(r)
    }

    /// Surface coordinates as the app sees them (a window's start at its card).
    pub(crate) fn local(&self, id: Id, x: f64, y: f64) -> (f32, f32) {
        let m = self.cx.wins.get(id).and_then(Option::as_ref).and_then(|w| w.window.as_ref()).map_or(0, WindowRole::margin) as f32;
        (x as f32 - m, y as f32 - m)
    }

    /// The edges of window `id`: near one the cursor shows how the window would
    /// change, and a press there has the compositor resize it. True when the event
    /// was the edge's (the app does not get it).
    fn window_edges(&mut self, id: Id, ev: Pointer) -> bool {
        use crate::edges::Edge;
        let Some(r) = self.cx.wins.get(id).and_then(Option::as_ref).and_then(|w| w.window.as_ref()) else { return false };
        let band = if r.margin() > 0 { crate::edges::Band::AROUND } else { crate::edges::Band::WITHIN };
        let live = !r.fullscreen && !r.tiled;
        let (size, fixed, controls) = (r.size, r.fixed, r.controls);
        let radius = crate::theme::current().num("style.radius");
        let at = |x: f32, y: f32| -> Option<Edge> {
            // The window's own controls win over the edge beside them.
            let e = if live && !controls.is_some_and(|cy| chrome::hit(size.0 as f32, cy, x, y).is_some()) { crate::edges::at((size.0 as f32, size.1 as f32), radius, band, x, y) } else { None };
            e.and_then(|e| e.but_fixed(fixed))
        };
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                // A drag that began in the app stays the app's.
                if self.cx.edges.held {
                    return false;
                }
                let was = self.cx.edges.over;
                let now = at(x, y);
                if was != now {
                    self.cx.edges.over = now;
                    if let Some(d) = &self.cx.cursor_dev {
                        d.set_shape(self.cx.edges.serial(), now.map_or(wp_cursor_shape_device_v1::Shape::Default, Edge::cursor));
                    }
                }
                match (was, now) {
                    (None, None) => false,
                    (None, Some(_)) => {
                        // Off the app's things, so nothing stays lit under the edge.
                        if matches!(ev, Pointer::Motion { .. }) {
                            self.window_controls(id, Pointer::Leave);
                            self.with(|app, cx| app.pointer(cx, id, Pointer::Leave));
                        }
                        true
                    }
                    (Some(_), Some(_)) => true,
                    (Some(_), None) => {
                        self.with(|app, cx| app.pointer(cx, id, Pointer::Enter { x, y }));
                        self.window_controls(id, Pointer::Motion { x, y });
                        true
                    }
                }
            }
            Pointer::Press { button: BTN_LEFT, x, y } => {
                // Where the press is, also when no motion came before it (touch).
                let Some(e) = at(x, y) else {
                    self.cx.edges.held = true;
                    return false;
                };
                trace_input(format_args!("resize {e:?}"));
                let (seat, serial) = (self.cx.seat.clone(), self.cx.serial);
                if let Some(r) = self.cx.win(id).and_then(|w| w.window.as_ref()) {
                    r.top.resize(&seat, serial, e.toplevel());
                }
                true
            }
            Pointer::Release { button: BTN_LEFT, .. } => {
                // The release of a press on an edge that the compositor did not take.
                !std::mem::take(&mut self.cx.edges.held)
            }
            Pointer::Leave => {
                self.cx.edges.held = false;
                // The app has had its Leave when the pointer came onto the edge.
                self.cx.edges.over.take().is_some()
            }
            _ => self.cx.edges.over.is_some(),
        }
    }

    /// Runs the window controls of window `id`: hover, and a press and release
    /// on one. True when the event was theirs (the app does not get it).
    pub(crate) fn window_controls(&mut self, id: Id, ev: Pointer) -> bool {
        let Some(r) = self.cx.win(id).and_then(|w| w.window.as_mut()) else { return false };
        let Some(cy) = r.controls else { return false };
        let width = r.size.0 as f32;
        let (hover, own) = match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => (chrome::hit(width, cy, x, y), false),
            Pointer::Leave => (None, false),
            Pointer::Press { button, x, y } => {
                let at = chrome::hit(width, cy, x, y);
                if button == BTN_LEFT {
                    r.ctl_press = at;
                }
                (at, at.is_some())
            }
            Pointer::Release { x, y, .. } => {
                let at = chrome::hit(width, cy, x, y);
                let Some(pressed) = r.ctl_press.take() else { return false };
                if at == Some(pressed) {
                    match pressed {
                        Control::Close => {
                            self.with(|app, cx| app.close_requested(cx, id));
                        }
                        Control::Fullscreen => {
                            let full = r.fullscreen;
                            self.cx.set_fullscreen(id, !full);
                        }
                    }
                }
                return true;
            }
            Pointer::Scroll { .. } => return false,
        };
        if hover != r.ctl_hover {
            r.ctl_hover = hover;
            self.cx.mark_area(id, chrome::area(width, cy));
        }
        own
    }

    /// The window the window menu is of: the one with the keyboard, else the first.
    fn menu_window(&self) -> Option<Id> {
        let focus = self.cx.keyboard_on.filter(|&i| self.cx.is_window(i)).or(self.cx.last_window).filter(|&i| self.cx.is_window(i));
        focus.or_else(|| (0..self.cx.wins.len()).find(|&i| self.cx.is_window(i)))
    }

    /// The window's menu as a reply ([`chrome::reply`]).
    fn menu_reply(&self, name: &str) -> String {
        let entries = self.menu_window().and_then(|id| self.app.as_ref().map(|a| a.window_menu(id))).unwrap_or_default();
        chrome::reply(name, &entries)
    }

    /// A window-menu message (`app-menu ...`, see [`chrome`]).
    fn window_menu(&mut self, name: &str, msg: &str) -> bool {
        let Some(req) = chrome::request(msg) else { return false };
        match req {
            chrome::Request::Ask { reply_to } => {
                send(reply_to, &self.menu_reply(name));
            }
            chrome::Request::Watch { reply_to } => {
                let sent = self.menu_reply(name);
                send(reply_to, &sent);
                self.cx.menu_watch.retain(|w| w.to != reply_to);
                self.cx.menu_watch.push(MenuWatch { to: reply_to.to_string(), sent, due: None });
            }
            chrome::Request::Unwatch { who } => self.cx.menu_watch.retain(|w| w.to != who),
            chrome::Request::Run(action) => {
                if let Some(id) = self.menu_window() {
                    self.with(|app, cx| app.window_menu_run(cx, id, action));
                    self.cx.menu_changed();
                }
            }
        }
        true
    }

    /// Sends the window's menu to who follows it, when it is time to look and it is
    /// not what was sent last.
    fn follow_menu(&mut self, name: &str) {
        let at = Instant::now();
        if !self.cx.menu_watch.iter().any(|w| w.due.is_some_and(|d| at >= d)) {
            return;
        }
        let now = self.menu_reply(name);
        // One that is not there any more has nothing to follow.
        self.cx.menu_watch.retain_mut(|w| {
            w.due = None;
            w.sent == now || {
                w.sent.clone_from(&now);
                send(&w.to, &w.sent)
            }
        });
    }

    /// The tint of the window in use, for who stands in its tone ([`crate::tone`]).
    fn window_tint(&self) -> Option<crate::tint::Tint> {
        self.menu_window().and_then(|id| self.cx.tint(id))
    }

    fn follow_tone(&mut self, name: &str) {
        if !self.cx.tone_watch.is_empty() {
            let tint = self.window_tint();
            self.cx.tone_watch.update(name, tint);
        }
    }

    pub(crate) fn id_of(&self, s: &WlSurface) -> Option<Id> {
        self.cx.wins.iter().position(|w| w.as_ref().is_some_and(|w| &w.ui.wl == s))
    }

    /// `trace tree`: every surface is painted whole again, saying what it holds.
    fn trace_tree(&mut self) {
        crate::trace::ask();
        for (id, slot) in self.cx.wins.iter_mut().enumerate() {
            if let Some(w) = slot.as_mut() {
                w.ui.invalidate_all();
                self.cx.trace_asked |= 1 << id.min(63);
            }
        }
    }

    fn render(&mut self) {
        let Some(app) = self.app.as_mut() else { return };
        let (shm, qh) = (self.cx.shm.clone(), self.cx.qh.clone());
        for (id, slot) in self.cx.wins.iter_mut().enumerate() {
            let Some(w) = slot.as_mut() else { continue };
            if let Some(a) = w.enter.as_mut().filter(|_| w.ui.shown() && !w.ui.frame_pending()) {
                // From when its first picture is there.
                a.to(1.0, crate::anim::NORMAL, crate::anim::Ease::Glide);
                let (v, ended) = (a.value(), !a.running());
                let changed = w.ui.set_opacity(v);
                if ended {
                    w.enter = None;
                }
                if !w.ui.dirty() {
                    if !ended {
                        // Also at the first turn, where nothing changed yet.
                        w.ui.commit_frame(&qh);
                    } else if changed {
                        w.ui.wl.commit();
                    }
                }
            }
            w.ui.glow();
            if w.configured && w.ui.ready() && !w.window.as_ref().is_some_and(|r| r.asking) {
                let animate = app.animating(id) || w.ui.paced() || w.enter.is_some();
                let nav = &mut self.cx.nav;
                let controls = w.window.as_ref().and_then(|r| r.controls.map(|cy| (r.size.0 as f32, cy)));
                // The window's tones, for all that is painted on it.
                let _worn = crate::theme::wear(w.tint);
                let asked = &mut self.cx.trace_asked;
                let mut paint = |cv: &mut Canvas| {
                    nav.before(id, cv);
                    // The keyboard's own use makes a tree already: the trace waits its turn.
                    let bit = 1u64 << id.min(63);
                    // One call per damaged area: the tree is made when the whole surface is painted.
                    let c = cv.clip();
                    let whole = c.0 <= 0.0 && c.1 <= 0.0 && c.2 >= cv.width() as f32 - 0.5 && c.3 >= cv.height() as f32 - 0.5;
                    crate::touch::painting(id, whole);
                    let gather = *asked & bit != 0 && whole && !nav.active();
                    if gather {
                        crate::access::begin();
                        cv.ask(true);
                    }
                    app.paint(id, cv);
                    if gather {
                        cv.ask(false);
                        let mut tree = crate::access::end();
                        let size = (cv.width() as f32, cv.height() as f32);
                        app.targets(id, &mut crate::nav::Targets { tree: &mut tree, size });
                        tree.name();
                        crate::trace::tree(id, (0.0, 0.0), size, &tree);
                        *asked &= !bit;
                    }
                    if crate::trace::on() {
                        crate::trace::painted(id, cv.clip());
                    }
                    nav.after(id, cv, controls, |t| app.targets(id, t));
                };
                match w.window.as_mut() {
                    None => {
                        w.ui.draw(&shm, &qh, animate, paint);
                    }
                    Some(role) => {
                        let look = WindowLook { margin: role.margin(), soft: role.soft, at: crate::glass::window_origin(id), full: role.fullscreen, controls: role.controls, hover: role.ctl_hover };
                        let (size, buf) = (role.size, &mut role.buf);
                        w.ui.draw(&shm, &qh, animate, |cv| paint_card(cv, size, buf, look, &mut paint));
                    }
                }
            }
        }
    }
}

/// Paints a window: the card's shadow and edge under the damaged area, then the
/// app's inside on a canvas whose (0, 0) is the card's corner, cut to the card's
/// rounded corners. Only the damaged part of the card is painted, in a buffer kept
/// between frames. A layer surface drawn as a card the same way (a panel with its
/// shadow, [`FRAME`] pixels around a `size` card) paints itself with it too.
pub fn paint_window(cv: &mut Canvas, size: (u32, u32), buf: &mut Vec<u8>, paint: impl FnOnce(&mut Canvas)) {
    paint_card(cv, size, buf, WindowLook { margin: FRAME, ..WindowLook::default() }, paint);
}

/// What the runtime adds to a window's card: its full-screen state (square, no
/// shadow) and its controls.
#[derive(Clone, Copy, Default)]
struct WindowLook {
    /// Space around the card (its shadow).
    margin: u32,
    /// Its shadow is a menu's.
    soft: bool,
    /// Where the surface sits on the screen, when known ([`crate::glass`]).
    at: Option<(f32, f32)>,
    full: bool,
    controls: Option<f32>,
    hover: Option<Control>,
}

fn paint_card(cv: &mut Canvas, size: (u32, u32), buf: &mut Vec<u8>, look: WindowLook, paint: impl FnOnce(&mut Canvas)) {
    let m = look.margin as f32;
    let (w, h) = (size.0 as f32, size.1 as f32);
    let t = crate::theme::current();
    // Full screen: the card fills the output, square, its shadow off screen.
    let radius = if look.full { 0.0 } else { t.num("style.radius").round() };
    // Without a margin (SwayFX draws the shadow) the light edge goes inside the
    // card, over the app's paint, below.
    let edge_inside = !look.full && look.margin == 0;
    if !look.full && !edge_inside {
        if look.soft {
            crate::hudmenu::shadow(cv, (m, m, w, h), radius);
        } else {
            crate::widgets::card_shell(cv, (m, m, w, h), radius);
        }
    }
    // The card and the damaged part of it, in device pixels.
    let s = cv.scale();
    let (cx0, cy0, cx1, cy1) = (cv.dev(m), cv.dev(m), cv.dev(m + w), cv.dev(m + h));
    let (ox, oy) = cv.origin();
    let (rw, rh) = (cv.raw_width() as i32, cv.raw_height() as i32);
    let (x0, y0) = (ox.max(cx0), oy.max(cy0));
    let (x1, y1) = ((ox + rw).min(cx1), (oy + rh).min(cy1));
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let (lw, lh) = ((x1 - x0) as u32, (y1 - y0) as u32);
    let len = lw as usize * lh as usize * 4;
    if buf.len() < len {
        buf.resize(len, 0);
    }
    let area = &mut buf[..len];
    // The body starts opaque (or at the theme's window opacity where windows are
    // blurred): what the app paints translucent is laid over it, so nothing of
    // the desktop shows through a window. Same cost as clearing the area.
    // Without a GPU compositor and with glass on: the frosted wallpaper under
    // the card instead ([`crate::glass::window_base`]).
    let off = ((x0 - cx0) as u32, (y0 - cy0) as u32);
    if !crate::glass::window_base(area, lw, lh, off, s, look.at, m, t.color("palette.panel")) {
        let (page, a) = (t.color("palette.panel"), t.window_opacity());
        fill_base(area, page, a);
        if a >= 1.0 && page.alpha() >= 1.0 {
            crate::glass::window_filled(page, lw, lh);
        }
    }
    if let Some(pm) = resvg::tiny_skia::PixmapMut::from_bytes(area, lw, lh) {
        // The card is off the surface's corner: its controls say where they are.
        let mut inner = Canvas::scaled(pm, (x0 - cx0) as u32, (y0 - cy0) as u32, size.0, size.1, s).part_of(cv, m, m);
        paint(&mut inner);
        if let Some(cy) = look.controls {
            chrome::paint(&mut inner, w, cy, look.full, look.hover);
        }
        if edge_inside {
            crate::widgets::card_edge_inside(&mut inner, (0.0, 0.0, w, h), radius);
        }
    }
    crate::glass::window_painted();
    let (dw, dh) = ((cx1 - cx0) as u32, (cy1 - cy0) as u32);
    crate::canvas::round_corners_at(area, lw, (x0 - cx0) as u32, (y0 - cy0) as u32, dw, dh, radius * s);
    if let Some(src) = resvg::tiny_skia::PixmapRef::from_bytes(area, lw, lh) {
        crate::canvas::blend_device(cv, src, 0, 0, lw, lh, x0, y0);
    }
}

/// Fills `area` (premultiplied RGBA) with `color` at opacity `a`.
fn fill_base(area: &mut [u8], color: resvg::tiny_skia::Color, a: f32) {
    let mut c = color;
    c.set_alpha(a.clamp(0.0, 1.0));
    let p = c.premultiply().to_color_u8();
    let px = [p.red(), p.green(), p.blue(), p.alpha()];
    if px == [0; 4] {
        area.fill(0);
        return;
    }
    crate::canvas::fill_px(area, px);
}

/// The message socket of app `name`: `$XDG_RUNTIME_DIR/lite/<name>.sock`.
pub fn socket_path(name: &str) -> PathBuf {
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    PathBuf::from(dir).join("lite").join(format!("{name}.sock"))
}

/// Sends `msg` to the running app `name`. False when it is not running.
pub fn send(name: &str, msg: &str) -> bool {
    // One that runs and does not read (it hangs) must not hang who sends too.
    let sent = UnixDatagram::unbound().and_then(|s| {
        s.set_nonblocking(true)?;
        s.send_to(msg.as_bytes(), socket_path(name))
    });
    match sent {
        Ok(_) => true,
        Err(e) => e.kind() == std::io::ErrorKind::WouldBlock,
    }
}

/// Command-line control: `<app> <command>` sends the command to the running app
/// and exits; `true` means "no command, run the app". Unknown commands print usage.
pub fn command_line(name: &str, commands: &[&str]) -> bool {
    let Some(cmd) = std::env::args().nth(1) else { return true };
    if !commands.contains(&cmd.as_str()) {
        eprintln!("usage: {name} [{}]", commands.join("|"));
        std::process::exit(2);
    }
    if !send(name, &cmd) {
        eprintln!("{name} is not running");
        std::process::exit(1);
    }
    std::process::exit(0);
}

/// Runs app `name` until the compositor goes away or [`Cx::quit`] is called.
/// `init` builds the app and creates its first surfaces.
pub fn run<A: App>(name: &str, init: impl FnOnce(&mut Cx<A>) -> A) {
    crate::theme::start();
    let conn = Connection::connect_to_env().expect("no Wayland compositor (WAYLAND_DISPLAY)");
    let (globals, mut queue) = registry_queue_init::<Runtime<A>>(&conn).expect("registry");
    let qh = queue.handle();
    let compositor: WlCompositor = globals.bind(&qh, 4..=6, ()).expect("wl_compositor");
    let shm: WlShm = globals.bind(&qh, 1..=1, ()).expect("wl_shm");
    let layer_shell: Option<ZwlrLayerShellV1> = globals.bind(&qh, 1..=4, ()).ok();
    let wm: Option<XdgWmBase> = globals.bind(&qh, 1..=5, ()).ok();
    let cursor_mgr: Option<WpCursorShapeManagerV1> = globals.bind(&qh, 1..=1, ()).ok();
    let alpha_mgr = if std::env::var_os("LITE_UI_CPU_FADE").is_some() { None } else { globals.bind(&qh, 1..=1, ()).ok() };
    let frac_mgr: Option<WpFractionalScaleManagerV1> = globals.bind(&qh, 1..=1, ()).ok();
    let viewporter: Option<WpViewporter> = globals.bind(&qh, 1..=1, ()).ok();
    crate::glass::bind(&globals, &qh);
    let seat: WlSeat = globals.bind(&qh, 1..=7, ()).expect("wl_seat");

    let mut rt = Runtime {
        app: None,
        cx: Cx {
            qh: qh.clone(),
            shm,
            compositor,
            layer_shell,
            wm,
            seat,
            serial: 0,
            cursor_mgr,
            alpha_mgr,
            frac_mgr,
            viewporter,
            cursor_dev: None,
            pointer: None,
            keyboard: None,
            wins: Vec::new(),
            screen: Screen::default(),
            told_screen: (0, 0),
            registry: Some(globals.registry().clone()),
            outputs: Default::default(),
            keymap: Keymap::default(),
            pointer_on: None,
            mouse_on: None,
            px: 0.0,
            py: 0.0,
            quit: false,
            keyboard_on: None,
            last_window: None,
            repeat: (25, 600),
            held: None,
            places: Vec::new(),
            move_pending: None,
            dnd: Default::default(),
            lock: Default::default(),
            awake: Default::default(),
            touch: None,
            fingers: Default::default(),
            finger_on: 0,
            menu_watch: Vec::new(),
            tone_watch: Default::default(),
            edges: Default::default(),
            written: Default::default(),
            nav: Default::default(),
            trace_asked: 0,
        },
    };
    rt.cx.bind_dnd(&globals);
    rt.cx.bind_lock(&globals);
    rt.cx.bind_outputs(&globals);
    rt.cx.bind_written(&globals);
    // The output's scale before the first surface: surfaces start at it, so the
    // first frame is drawn at the right resolution (one round trip, well under
    // a millisecond).
    if rt.cx.has_output() {
        let _ = queue.roundtrip(&mut rt);
    }
    rt.app = Some(Box::new(init(&mut rt.cx)));
    if rt.app.as_ref().is_some_and(|a| a.locks_session()) && !rt.cx.lock_session(&globals) {
        rt.with(|app, cx| app.session_lock(cx, crate::lock::LockEvent::Refused));
    }
    if rt.app.as_ref().is_some_and(|a| a.takes_drops()) {
        rt.cx.watch_drags();
    }

    let path = socket_path(name);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::remove_file(&path);
    let sock = UnixDatagram::bind(&path).expect("message socket");
    sock.set_nonblocking(true).ok();
    // Theme files are watched: an edit shows in every app at once.
    let watcher = if rt.app.as_ref().is_some_and(|a| a.uses_theme()) { crate::theme::Watcher::new() } else { None };

    let mut overdue = Overdue::default();
    while !rt.cx.quit {
        crate::anim::begin_turn();
        rt.with(|app, cx| app.tick(cx));
        rt.follow_awake(&globals);
        rt.render();
        // What the keyboard asked for shows in the next frame.
        if rt.nav_turn() {
            continue;
        }
        rt.cx.tell_written();
        rt.follow_tone(name);
        // Input and messages that wake the loop see the real time.
        crate::anim::end_turn();
        queue.flush().ok();
        // Quit from tick or paint: end now, not after the next event.
        if rt.cx.quit {
            break;
        }
        let Some(guard) = queue.prepare_read() else {
            queue.dispatch_pending(&mut rt).expect("wayland dispatch");
            continue;
        };
        let app = rt.app.as_ref().expect("app");
        let mut timeout = overdue.wait(app.wake_in());
        // Animations advance on frame callbacks; this only covers a compositor that
        // stops sending them (a hidden output), so a motion still ends.
        if (0..rt.cx.wins.len()).any(|id| rt.cx.exists(id) && app.animating(id)) {
            timeout = if timeout < 0 { 40 } else { timeout.min(40) };
        }
        if let Some(at) = rt.cx.fingers.due() {
            let ms = at.saturating_duration_since(Instant::now()).as_millis() as i32 + 1;
            timeout = if timeout < 0 { ms } else { timeout.min(ms) };
        }
        if let Some((_, at)) = rt.cx.held {
            let ms = at.saturating_duration_since(Instant::now()).as_millis().min(i32::MAX as u128) as i32 + 1;
            timeout = if timeout < 0 { ms } else { timeout.min(ms) };
        }
        if let Some(at) = rt.cx.menu_watch.iter().filter_map(|w| w.due).min() {
            let ms = at.saturating_duration_since(Instant::now()).as_millis() as i32 + 1;
            timeout = if timeout < 0 { ms } else { timeout.min(ms) };
        }
        if let Some(d) = rt.cx.wins.iter().flatten().filter_map(|w| w.ui.glow_in()).min() {
            let ms = d.as_millis() as i32 + 1;
            timeout = if timeout < 0 { ms } else { timeout.min(ms) };
        }
        let (wl_ready, sock_ready, theme_ready, extra, glass_ready, drop_ready) = {
            let fd = guard.connection_fd();
            let extra_fds = app.fds();
            let mut fds = vec![PollFd::new(&fd, PollFlags::IN), PollFd::new(&sock, PollFlags::IN)];
            let theme_fd = watcher.as_ref().map(|w| w.fd());
            if let Some(t) = &theme_fd {
                fds.push(PollFd::new(t, PollFlags::IN));
            }
            // sway's window events while glass follows the windows' places.
            // SAFETY: the tracker keeps the socket open until the next call.
            let glass_fd = crate::glass::tracker_fd().map(|f| unsafe { std::os::fd::BorrowedFd::borrow_raw(f) });
            let glass_at = fds.len();
            if let Some(g) = &glass_fd {
                fds.push(PollFd::new(g, PollFlags::IN));
            }
            // What was dropped on a window, while it comes in.
            let drop_fd = rt.cx.dnd.pipe();
            let drop_at = fds.len();
            if let Some(d) = &drop_fd {
                fds.push(PollFd::new(d, PollFlags::IN));
            }
            let first_extra = fds.len();
            fds.extend(extra_fds.iter().map(|f| PollFd::new(f, PollFlags::IN)));
            let polled = poll(&mut fds, timeout);
            overdue.polled(timeout, polled.as_ref().is_ok_and(|n| *n == 0));
            match polled {
                Ok(_) => (
                    !fds[0].revents().is_empty(),
                    fds[1].revents().contains(PollFlags::IN),
                    theme_fd.is_some() && fds[2].revents().contains(PollFlags::IN),
                    fds[first_extra..].iter().map(|f| !f.revents().is_empty()).collect::<Vec<_>>(),
                    glass_fd.is_some() && !fds[glass_at].revents().is_empty(),
                    drop_fd.is_some() && !fds[drop_at].revents().is_empty(),
                ),
                Err(_) => (false, false, false, Vec::new(), false, false),
            }
        };
        if wl_ready {
            if let Err(e) = guard.read() {
                if matches!(&e, wayland_client::backend::WaylandError::Io(io) if io.kind() == std::io::ErrorKind::WouldBlock) {
                    continue;
                }
                eprintln!("{name}: lost the compositor");
                break;
            }
        } else {
            drop(guard);
        }
        queue.dispatch_pending(&mut rt).expect("wayland dispatch");
        if sock_ready {
            // Room for a sentence (`lite-chat ask <text>`) and a window's menus.
            let mut buf = [0u8; chrome::MAX_MESSAGE];
            while let Ok(n) = sock.recv(&mut buf) {
                let msg = String::from_utf8_lossy(&buf[..n]).trim().to_string();
                if crate::trace::on() && msg == crate::trace::ASK {
                    rt.trace_tree();
                    continue;
                }
                if let Some(what) = msg.strip_prefix("touch ").filter(|_| crate::trace::on()) {
                    rt.test_touch(&conn, what);
                    continue;
                }
                let tint = rt.window_tint();
                if !rt.window_menu(name, &msg) && !rt.cx.tone_watch.message(name, &msg, || tint) {
                    rt.with(|app, cx| app.message(cx, &msg));
                    rt.cx.menu_changed();
                }
            }
        }
        if theme_ready && watcher.as_ref().is_some_and(|w| w.changed()) {
            if rt.cx.any_shown() {
                // On screen: read now, and repaint only when the look changed.
                let text = crate::theme::text_scale();
                if crate::theme::reload() {
                    for w in rt.cx.wins.iter_mut().flatten() {
                        w.ui.stage.theme_changed();
                    }
                    rt.with(|app, cx| app.theme_changed(cx));
                    if crate::theme::text_scale() != text {
                        rt.text_resized();
                    }
                }
            } else {
                // Nothing on screen: read when something is shown again.
                crate::theme::invalidate();
                rt.with(|app, cx| app.theme_changed(cx));
            }
        }
        if glass_ready {
            for id in crate::glass::tracker_ready(&mut rt.cx) {
                rt.cx.mark(id);
            }
        }
        for id in crate::glass::tracker_resync(&mut rt.cx) {
            rt.cx.mark(id);
        }
        if drop_ready {
            rt.read_drop();
        }
        for (i, ready) in extra.into_iter().enumerate() {
            if ready {
                rt.with(|app, cx| app.fd_ready(cx, i));
                rt.cx.menu_changed();
            }
        }
        if rt.cx.fingers.due().is_some() {
            let events = rt.cx.fingers.tick(Instant::now());
            rt.fingers_coast(&conn, events);
        }
        // A held key repeats once its time comes.
        if let Some((raw, at)) = rt.cx.held {
            let now = Instant::now();
            if now >= at {
                let every = Duration::from_millis((1000 / rt.cx.repeat.0.max(1)) as u64);
                rt.cx.held = Some((raw, now + every));
                let k = rt.cx.keymap.press(raw);
                if !rt.nav_key(k) {
                    rt.with(|app, cx| app.key(cx, k));
                }
                rt.cx.menu_changed();
            }
        }
        rt.follow_menu(name);
    }
    let _ = std::fs::remove_file(&path);
    // An unlock must reach the compositor before the connection closes.
    if rt.cx.lock.sync {
        let _ = queue.roundtrip(&mut rt);
    }
}

/// Keeps a deadline nobody serves from eating a processor: an app whose
/// `wake_in` stays at zero while nothing happens would turn the loop without end.
#[derive(Default)]
struct Overdue {
    /// Turns in a row that did not wait and found nothing.
    idle: u32,
}

impl Overdue {
    /// Work cut in slices may ask for a few turns at once.
    const FREE: u32 = 32;
    /// The wait after that, in milliseconds: about one frame.
    const PACE: i32 = 16;

    /// The poll timeout for what the app asked, -1 for none. Rounded up: cut to
    /// 0, the last part of a millisecond would be spent turning.
    fn wait(&self, wake: Option<Duration>) -> i32 {
        let Some(d) = wake else { return -1 };
        let ms = d.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as i32;
        if self.idle >= Self::FREE {
            ms.max(Self::PACE)
        } else {
            ms
        }
    }

    /// What the poll did: `empty` when no descriptor was ready.
    fn polled(&mut self, timeout: i32, empty: bool) {
        if !empty {
            self.idle = 0;
        } else if timeout == 0 {
            self.idle = self.idle.saturating_add(1);
        } else if timeout != Self::PACE {
            self.idle = 0;
        }
    }
}

#[cfg(test)]
mod overdue_tests {
    use super::*;

    #[test]
    fn a_deadline_nobody_serves_is_paced() {
        let mut o = Overdue::default();
        let zero = Some(Duration::ZERO);
        for _ in 0..Overdue::FREE {
            assert_eq!(o.wait(zero), 0);
            o.polled(0, true);
        }
        for _ in 0..3 {
            assert_eq!(o.wait(zero), Overdue::PACE);
            o.polled(Overdue::PACE, true);
        }
        // Something happened: free turns again.
        o.polled(Overdue::PACE, false);
        assert_eq!(o.wait(zero), 0);
    }

    #[test]
    fn waits_are_rounded_up() {
        let o = Overdue::default();
        assert_eq!(o.wait(None), -1);
        assert_eq!(o.wait(Some(Duration::from_micros(300))), 1);
        assert_eq!(o.wait(Some(Duration::from_millis(40))), 40);
    }
}

// ---------- Wayland events ----------

impl<A: App> Dispatch<WlRegistry, GlobalListContents> for Runtime<A> {
    fn event(rt: &mut Self, _: &WlRegistry, event: <WlRegistry as wayland_client::Proxy>::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {
        rt.lock_registry(&event);
        rt.outputs_registry(&event);
    }
}

macro_rules! ignore {
    ($($iface:ty),*) => {$(
        impl<A: App> Dispatch<$iface, ()> for Runtime<A> {
            fn event(_: &mut Self, _: &$iface, _: <$iface as wayland_client::Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        }
    )*};
}
ignore!(WlCompositor, ZwlrLayerShellV1, WpCursorShapeManagerV1, WpCursorShapeDeviceV1, WlRegion, WpFractionalScaleManagerV1, WpViewporter, WpViewport);

/// `LITE_UI_SCALE`: draws every surface at this scale whatever the compositor
/// prefers (tests, screenshots).
fn forced_scale() -> Option<f32> {
    static S: std::sync::OnceLock<Option<f32>> = std::sync::OnceLock::new();
    *S.get_or_init(|| std::env::var("LITE_UI_SCALE").ok().and_then(|v| v.trim().parse::<f32>().ok()).filter(|s| *s > 0.0 && *s <= 4.0))
}

impl<A: App> Runtime<A> {
    /// The compositor prefers scale `s` for surface `id`: draw it at that
    /// resolution from the next frame (sizes stay logical, nothing is laid out
    /// again).
    fn set_scale(&mut self, id: Id, s: f32) {
        let s = forced_scale().unwrap_or(s);
        if let Some(w) = self.cx.win(id) {
            w.ui.set_scale(s);
        }
    }
}

impl<A: App> Dispatch<WlSurface, ()> for Runtime<A> {
    fn event(rt: &mut Self, surface: &WlSurface, event: wayland_client::protocol::wl_surface::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wayland_client::protocol::wl_surface::Event::Enter { output } = &event {
            if let Some(id) = rt.id_of(surface) {
                rt.cx.outputs.entered(id, output);
            }
            return;
        }
        // Integer scales, when there is no fractional-scale protocol.
        if let wayland_client::protocol::wl_surface::Event::PreferredBufferScale { factor } = event {
            if rt.cx.frac_mgr.is_none() || rt.cx.viewporter.is_none() {
                if let Some(id) = rt.id_of(surface) {
                    rt.set_scale(id, factor.max(1) as f32);
                }
            }
        }
    }
}

impl<A: App> Dispatch<WpFractionalScaleV1, Id> for Runtime<A> {
    fn event(rt: &mut Self, _: &WpFractionalScaleV1, event: wp_fractional_scale_v1::Event, id: &Id, _: &Connection, _: &QueueHandle<Self>) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            rt.set_scale(*id, scale as f32 / 120.0);
        }
    }
}

impl<A: App> Dispatch<XdgWmBase, ()> for Runtime<A> {
    fn event(_: &mut Self, wm: &XdgWmBase, event: xdg_wm_base::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm.pong(serial);
        }
    }
}

impl<A: App> Dispatch<XdgSurface, Id> for Runtime<A> {
    fn event(rt: &mut Self, xs: &XdgSurface, event: xdg_surface::Event, id: &Id, conn: &Connection, qh: &QueueHandle<Self>) {
        let xdg_surface::Event::Configure { serial } = event else { return };
        xs.ack_configure(serial);
        let Some(w) = rt.cx.win(*id).filter(|w| w.window.as_ref().is_some_and(|r| &r.xdg == xs)) else { return };
        let role = w.window.as_mut().expect("window");
        let m = 2 * role.margin();
        if w.configured && role.pulled {
            // sway goes on with the next step only once this one is committed.
            w.ui.wl.commit();
            if role.asking {
                role.again = true;
                return;
            }
            if role.pending != (role.size.0 + m, role.size.1 + m) {
                if !std::mem::replace(&mut role.asking, true) {
                    (role.asked, role.again) = (0, false);
                    conn.display().sync(qh, Settle { id: *id, sent: false });
                    let _ = conn.flush();
                }
                return;
            }
        }
        rt.resized(*id, conn, qh);
    }
}

/// While an edge is pulled: a step was answered with the size the window has, and
/// this comes back once the compositor saw that.
///
/// sway takes the size a floating window commits for the one it wants, over a newer
/// one the pointer asked for in the meantime (while the app was painting): the pulled
/// edge trails and the opposite one shakes. An answer without a new size has it send
/// the newest first, and only that one is taken. It asks twice: wlroots sends a new
/// size after it is done with what the client sent, so after the first answer. While
/// sizes keep coming it asks again, up to [`Settle::MOST`] times (a few milliseconds),
/// and the window waits with its painting: so the last size of a pull wins, however
/// quickly the button goes up.
struct Settle {
    id: Id,
    /// The newest size was sent before this answer.
    sent: bool,
}

impl Settle {
    const MOST: u8 = 8;
}

impl<A: App> Dispatch<wayland_client::protocol::wl_callback::WlCallback, Settle> for Runtime<A> {
    fn event(rt: &mut Self, _: &wayland_client::protocol::wl_callback::WlCallback, _: wayland_client::protocol::wl_callback::Event, ask: &Settle, conn: &Connection, qh: &QueueHandle<Self>) {
        let Some(role) = rt.cx.win(ask.id).and_then(|w| w.window.as_mut()).filter(|r| r.asking) else { return };
        if ask.sent && std::mem::take(&mut role.again) && role.asked < Settle::MOST {
            role.asked += 1;
            conn.display().sync(qh, Settle { id: ask.id, sent: false });
            let _ = conn.flush();
        } else if ask.sent {
            role.asking = false;
            rt.resized(ask.id, conn, qh);
        } else {
            conn.display().sync(qh, Settle { id: ask.id, sent: true });
            let _ = conn.flush();
        }
    }
}

impl<A: App> Runtime<A> {
    /// Takes the size the compositor last configured for window `id`.
    fn resized(&mut self, id: Id, conn: &Connection, qh: &QueueHandle<Self>) {
        let rt = self;
        let compositor = rt.cx.compositor.clone();
        let screen = rt.cx.screen_size();
        let alpha = rt.cx.alpha_mgr.clone();
        let Some(w) = rt.cx.win(id) else { return };
        let Some(role) = w.window.as_mut() else { return };
        let (pw, ph) = role.pending;
        // When the app picks its size, keep the card inside the usable area, with a
        // small gap, so a big default never slides under the bar or off the screen.
        // sway centers a new floating window on the whole output, so the space of a top
        // bar (LITE_UI_RESERVE_TOP) is kept free on both sides of it.
        let fit = fit_side;
        // Without configure_bounds (sway 1.12 sends none) the output's size stands in.
        let bounds = if role.bounds.0 > 0 && role.bounds.1 > 0 { role.bounds } else { screen };
        // The window geometry holds the card and its shadow (see `WindowRole::margin`):
        // sizes from the compositor include the margin on both sides.
        let m = role.margin();
        let size = (
            if pw == 0 { fit(role.size.0 + 2 * m, bounds.0, 0).saturating_sub(2 * m) } else { pw.saturating_sub(2 * m) },
            if ph == 0 { fit(role.size.1 + 2 * m, bounds.1, reserve_top()).saturating_sub(2 * m) } else { ph.saturating_sub(2 * m) },
        );
        let size = (size.0.max(1), size.1.max(1));
        let first = !w.configured;
        role.xdg.set_window_geometry(0, 0, (size.0 + 2 * m) as i32, (size.1 + 2 * m) as i32);
        // Full screen in the space the window already filled: the outer size stays, the
        // card grows over its margin.
        let grown = std::mem::replace(&mut role.size, size) != size;
        let pulled = std::mem::replace(&mut role.pulled, role.resizing);
        let full_changed = std::mem::take(&mut role.full_changed);
        let changed = w.ui.resize(size.0 + 2 * m, size.1 + 2 * m) || grown;
        // Clicks on the shadow go to what is under it, but for a band along the card
        // that resizes the window.
        let out = if role.fixed == (true, true) { 0 } else { m.min(crate::edges::OUTSIDE as u32) };
        let region = compositor.create_region(qh, ());
        // A tile leaves its sides to the gap between it and the next.
        let pass = if role.tiled && !role.fullscreen { crate::edges::PASS as i32 } else { 0 };
        let from = (m - out) as i32 + pass;
        region.add(from, from, (size.0 + 2 * out) as i32 - 2 * pass, (size.1 + 2 * out) as i32 - 2 * pass);
        w.ui.wl.set_input_region(Some(&region));
        region.destroy();
        w.configured = true;
        // It fades in where the compositor does that by itself: no frame is painted for it.
        if first && crate::motion::level() != crate::motion::Level::Off && w.ui.enable_opacity(alpha.as_ref(), qh) {
            w.ui.set_opacity(0.0);
            w.enter = Some(crate::anim::Anim::new(0.0));
        }
        // A window that follows the pointer paints once per frame, not once per size.
        w.ui.pace(changed && !first);
        if changed && pulled {
            w.ui.stretch();
            // Now: painting comes next, and the longer the compositor waits, the more
            // of the pointer's way this size undoes.
            let _ = conn.flush();
        }
        trace_input(format_args!("window {id} card {}x{} margin {m}", size.0, size.1));
        if changed || first || full_changed {
            w.ui.invalidate_all();
            rt.with(|app, cx| app.configured(cx, id, size.0, size.1));
        }
    }
}

impl<A: App> Dispatch<XdgToplevel, Id> for Runtime<A> {
    fn event(rt: &mut Self, top: &XdgToplevel, event: xdg_toplevel::Event, id: &Id, _: &Connection, _: &QueueHandle<Self>) {
        let id = *id;
        if !rt.cx.win(id).is_some_and(|w| w.window.as_ref().is_some_and(|r| &r.top == top)) {
            return;
        }
        match event {
            xdg_toplevel::Event::Configure { width, height, states } => {
                let is = |s: xdg_toplevel::State| states.as_chunks::<4>().0.iter().any(|c| u32::from_ne_bytes(*c) == s as u32);
                let (full, tiled) = (is(xdg_toplevel::State::Fullscreen), is(xdg_toplevel::State::TiledLeft));
                let mut mark = None;
                if let Some(r) = rt.cx.win(id).and_then(|w| w.window.as_mut()) {
                    r.pending = (width.max(0) as u32, height.max(0) as u32);
                    r.resizing = is(xdg_toplevel::State::Resizing);
                    r.pulled |= r.resizing;
                    crate::glass::configured();
                    if (r.fullscreen, r.tiled) != (full, tiled) {
                        (r.fullscreen, r.tiled) = (full, tiled);
                        r.full_changed = true;
                        // The window moved under the pointer: no hover until it moves.
                        r.ctl_hover = None;
                        mark = r.controls.map(|cy| (r.size.0 as f32, cy));
                    }
                }
                if let Some((w, cy)) = mark {
                    rt.cx.mark_area(id, chrome::area(w, cy));
                }
            }
            xdg_toplevel::Event::ConfigureBounds { width, height } => {
                if let Some(r) = rt.cx.win(id).and_then(|w| w.window.as_mut()) {
                    r.bounds = (width.max(0) as u32, height.max(0) as u32);
                }
            }
            xdg_toplevel::Event::Close => {
                rt.with(|app, cx| app.close_requested(cx, id));
            }
            _ => {}
        }
    }
}

macro_rules! to_ui {
    ($($iface:ty : $data:ty),*) => {$(
        impl<A: App> Dispatch<$iface, $data> for Runtime<A> {
            fn event(state: &mut Self, proxy: &$iface, event: <$iface as wayland_client::Proxy>::Event, data: &$data, conn: &Connection, qh: &QueueHandle<Self>) {
                <Ui as Dispatch<$iface, $data, Self>>::event(state, proxy, event, data, conn, qh)
            }
        }
    )*};
}
to_ui!(WlShm: (), wayland_client::protocol::wl_shm_pool::WlShmPool: PoolData, wayland_client::protocol::wl_buffer::WlBuffer: BufFlag,
    wayland_client::protocol::wl_callback::WlCallback: FrameFlag, AlphaManager: (), AlphaSurface: ());

impl<A: App> Dispatch<ZwlrLayerSurfaceV1, Id> for Runtime<A> {
    fn event(rt: &mut Self, ls: &ZwlrLayerSurfaceV1, event: zwlr_layer_surface_v1::Event, id: &Id, _: &Connection, _: &QueueHandle<Self>) {
        let id = *id;
        match event {
            zwlr_layer_surface_v1::Event::Configure { serial, width, height } => {
                ls.ack_configure(serial);
                let Some(w) = rt.cx.win(id).filter(|w| w.layer.as_ref() == Some(ls)) else { return };
                // Only a new size repaints: configures that just move the surface
                // (a margin slide) cost nothing.
                let first = !w.configured;
                let changed = w.ui.resize(width, height);
                w.configured = true;
                let (w, h) = w.ui.size();
                rt.surface_found(id);
                if changed || first {
                    rt.with(|app, cx| app.configured(cx, id, w, h));
                }
            }
            zwlr_layer_surface_v1::Event::Closed if rt.cx.win(id).is_some_and(|w| w.layer.as_ref() == Some(ls)) => {
                rt.layer_closed(id);
            }
            _ => {}
        }
    }
}

impl<A: App> Dispatch<WlSeat, ()> for Runtime<A> {
    fn event(rt: &mut Self, seat: &WlSeat, event: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_seat::Event::Capabilities { capabilities: WEnum::Value(caps) } = event {
            let cx = &mut rt.cx;
            // A device that goes away (the only mouse unplugged, a virtual one
            // closed) is released, so the next one is bound again.
            let has_pointer = caps.contains(wl_seat::Capability::Pointer);
            if has_pointer && cx.pointer.is_none() {
                let p = seat.get_pointer(qh, ());
                cx.cursor_dev = cx.cursor_mgr.as_ref().map(|m| m.get_pointer(&p, qh, ()));
                cx.pointer = Some(p);
            } else if !has_pointer {
                if let Some(d) = cx.cursor_dev.take() {
                    d.destroy();
                }
                if let Some(p) = cx.pointer.take() {
                    if wayland_client::Proxy::version(&p) >= 3 {
                        p.release();
                    }
                }
                cx.pointer_on = None;
                cx.mouse_on = None;
            }
            let has_touch = caps.contains(wl_seat::Capability::Touch);
            if has_touch && cx.touch.is_none() {
                cx.touch = Some(seat.get_touch(qh, ()));
            } else if !has_touch {
                if let Some(t) = cx.touch.take() {
                    if wayland_client::Proxy::version(&t) >= 3 {
                        t.release();
                    }
                }
            }
            let has_keyboard = caps.contains(wl_seat::Capability::Keyboard);
            if has_keyboard && cx.keyboard.is_none() {
                cx.keyboard = Some(seat.get_keyboard(qh, ()));
            } else if !has_keyboard {
                cx.held = None;
                if let Some(k) = cx.keyboard.take() {
                    if wayland_client::Proxy::version(&k) >= 3 {
                        k.release();
                    }
                }
            }
        }
    }
}

impl<A: App> Dispatch<WlPointer, ()> for Runtime<A> {
    fn event(rt: &mut Self, _: &WlPointer, event: wl_pointer::Event, _: &(), conn: &Connection, _: &QueueHandle<Self>) {
        if tracing_input() && !matches!(event, wl_pointer::Event::Frame) {
            trace_input(format_args!("wl {event:?} on {:?}", rt.cx.pointer_on));
        }
        let (id, ev) = match event {
            wl_pointer::Event::Enter { serial, surface, surface_x, surface_y } => {
                let Some(id) = rt.id_of(&surface) else { return };
                crate::glass::pointer(true);
                if let Some(d) = &rt.cx.cursor_dev {
                    d.set_shape(serial, wp_cursor_shape_device_v1::Shape::Default);
                }
                rt.cx.edges.entered(serial);
                rt.cx.pointer_on = Some(id);
                (rt.cx.px, rt.cx.py) = rt.local(id, surface_x, surface_y);
                rt.cx.mouse_on = Some((id, rt.cx.px, rt.cx.py));
                (id, Pointer::Enter { x: rt.cx.px, y: rt.cx.py })
            }
            wl_pointer::Event::Leave { .. } => {
                rt.cx.move_pending = None;
                rt.cx.mouse_on = None;
                let Some(id) = rt.cx.pointer_on.take() else { return };
                (id, Pointer::Leave)
            }
            wl_pointer::Event::Motion { surface_x, surface_y, .. } => {
                let Some(id) = rt.mouse(conn) else { return };
                crate::glass::pointer(false);
                (rt.cx.px, rt.cx.py) = rt.local(id, surface_x, surface_y);
                rt.cx.mouse_on = Some((id, rt.cx.px, rt.cx.py));
                let waits = rt.cx.move_pending.is_some();
                rt.cx.follow_move(id, rt.cx.px, rt.cx.py);
                if waits && rt.cx.move_pending.is_none() {
                    let _ = conn.flush();
                }
                (id, Pointer::Motion { x: rt.cx.px, y: rt.cx.py })
            }
            wl_pointer::Event::Button { serial, button, state: WEnum::Value(bs), .. } => {
                let Some(id) = rt.mouse(conn) else { return };
                crate::glass::pointer(false);
                rt.cx.serial = serial;
                let (x, y) = (rt.cx.px, rt.cx.py);
                match bs {
                    wl_pointer::ButtonState::Pressed => {
                        rt.nav_stop();
                        (id, Pointer::Press { button, x, y })
                    }
                    _ => {
                        rt.cx.move_pending = None;
                        (id, Pointer::Release { button, x, y })
                    }
                }
            }
            wl_pointer::Event::Axis { axis: WEnum::Value(wl_pointer::Axis::VerticalScroll), value, .. } => {
                let Some(id) = rt.mouse(conn) else { return };
                (id, Pointer::Scroll { dy: value as f32 })
            }
            _ => return,
        };
        if !matches!(ev, Pointer::Motion { .. } | Pointer::Enter { .. } | Pointer::Leave) {
            rt.cx.fingers.rest();
        }
        rt.deliver(conn, id, ev);
    }
}

impl<A: App> Runtime<A> {
    /// The surface the mouse is on. After a finger the mouse is still where it was, and the
    /// compositor does not say again that it entered: the app hears it here.
    fn mouse(&mut self, conn: &Connection) -> Option<Id> {
        if self.cx.pointer_on.is_none() {
            let (id, x, y) = self.cx.mouse_on.filter(|m| self.cx.exists(m.0))?;
            self.cx.pointer_on = Some(id);
            (self.cx.px, self.cx.py) = (x, y);
            self.deliver(conn, id, Pointer::Enter { x, y });
        }
        self.cx.pointer_on
    }

    /// A pointer event of surface `id`, from the mouse or a finger.
    fn deliver(&mut self, conn: &Connection, id: Id, ev: Pointer) {
        let rt = self;
        rt.cx.stage_pointer(id, ev);
        if rt.window_edges(id, ev) {
            // The compositor pulls from where the pointer is when it hears of it: at
            // once, not after the next paint.
            if matches!(ev, Pointer::Press { .. }) {
                let _ = conn.flush();
            }
            return;
        }
        if rt.window_controls(id, ev) {
            trace_input(format_args!("controls took {ev:?}"));
            return;
        }
        if tracing_input() && !matches!(ev, Pointer::Motion { .. }) {
            trace_input(format_args!("app gets {ev:?} on {id}"));
        }
        if !matches!(ev, Pointer::Motion { .. }) {
            crate::trace::line(|| serde_json::json!({ "t": "pointer", "id": id, "ev": format!("{ev:?}") }));
        }
        rt.with(|app, cx| app.pointer(cx, id, ev));
        if matches!(ev, Pointer::Press { .. } | Pointer::Release { .. }) {
            rt.cx.menu_changed();
        }
    }
}

impl<A: App> Runtime<A> {
    /// What the fingers did, given to the surface they are on. A finger is where the
    /// pointer is, for what asks.
    fn fingers(&mut self, conn: &Connection, id: Id, events: crate::touch::Events) {
        for ev in events {
            if !self.cx.exists(id) {
                return;
            }
            if let Pointer::Enter { x, y } | Pointer::Motion { x, y } | Pointer::Press { x, y, .. } = ev {
                self.cx.pointer_on = Some(id);
                (self.cx.px, self.cx.py) = (x, y);
            }
            if matches!(ev, Pointer::Press { .. }) {
                self.nav_stop();
            }
            if matches!(ev, Pointer::Release { .. }) {
                self.cx.move_pending = None;
            }
            if let Pointer::Motion { x, y } = ev {
                self.cx.follow_move(id, x, y);
            }
            self.deliver(conn, id, ev);
            if ev == Pointer::Leave && self.cx.pointer_on == Some(id) {
                self.cx.pointer_on = None;
            }
        }
    }

    /// The list keeps moving after the finger left: the wheel where it was.
    fn fingers_coast(&mut self, conn: &Connection, events: crate::touch::Events) {
        let id = self.cx.finger_on;
        for ev in events {
            if self.cx.exists(id) {
                self.cx.pointer_on = Some(id);
                self.deliver(conn, id, ev);
                self.cx.pointer_on = None;
            }
        }
    }

    /// A finger came down on surface `id` at (`x`, `y`) of it.
    fn finger_down(&mut self, conn: &Connection, id: Id, finger: i32, x: f32, y: f32) {
        crate::glass::pointer(false);
        let events = self.cx.fingers.down(finger, x, y, Instant::now());
        if !events.is_empty() {
            self.cx.finger_on = id;
            self.cx.fingers.landed(id);
            if crate::touch::has_grabs(id) {
                // Where they are after what scrolled or closed since: a paint tells it
                // before the finger has moved far.
                self.cx.mark(id);
            }
        }
        self.fingers(conn, id, events);
    }

    fn finger_moved(&mut self, conn: &Connection, finger: i32, x: f32, y: f32) {
        let events = self.cx.fingers.motion(finger, x, y, Instant::now());
        self.fingers(conn, self.cx.finger_on, events);
    }

    fn finger_up(&mut self, conn: &Connection, finger: i32) {
        let events = self.cx.fingers.up(finger, Instant::now());
        self.fingers(conn, self.cx.finger_on, events);
    }

    /// `touch down X Y`, `touch move X Y`, `touch up` from the tests, on the first
    /// window: the headless compositor has no touch screen. Only when tracing.
    fn test_touch(&mut self, conn: &Connection, what: &str) {
        let mut words = what.split_whitespace();
        let kind = words.next().unwrap_or("");
        let mut at = words.filter_map(|w| w.parse::<f32>().ok());
        let (x, y) = (at.next().unwrap_or(0.0), at.next().unwrap_or(0.0));
        let Some(id) = (0..self.cx.wins.len()).find(|&i| self.cx.exists(i)) else { return };
        match kind {
            "down" => self.finger_down(conn, id, 0, x, y),
            "move" => self.finger_moved(conn, 0, x, y),
            "up" => self.finger_up(conn, 0),
            _ => {}
        }
    }
}

impl<A: App> Dispatch<WlTouch, ()> for Runtime<A> {
    fn event(rt: &mut Self, _: &WlTouch, event: wl_touch::Event, _: &(), conn: &Connection, _: &QueueHandle<Self>) {
        if tracing_input() && !matches!(event, wl_touch::Event::Frame) {
            trace_input(format_args!("wl {event:?}"));
        }
        match event {
            wl_touch::Event::Down { serial, surface, id: finger, x, y, .. } => {
                let Some(id) = rt.id_of(&surface) else { return };
                // Moving and resizing a window are asked with the touch's serial.
                rt.cx.serial = serial;
                let (x, y) = rt.local(id, x, y);
                rt.finger_down(conn, id, finger, x, y);
            }
            wl_touch::Event::Motion { id: finger, x, y, .. } => {
                if rt.cx.exists(rt.cx.finger_on) {
                    let (x, y) = rt.local(rt.cx.finger_on, x, y);
                    rt.finger_moved(conn, finger, x, y);
                }
            }
            wl_touch::Event::Up { id: finger, .. } => rt.finger_up(conn, finger),
            wl_touch::Event::Cancel => {
                let events = rt.cx.fingers.cancel();
                rt.fingers(conn, rt.cx.finger_on, events);
            }
            _ => {}
        }
    }
}

impl<A: App> Dispatch<WlKeyboard, ()> for Runtime<A> {
    fn event(rt: &mut Self, _: &WlKeyboard, event: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_keyboard::Event::Keymap { format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1), fd, size } => {
                rt.cx.keymap.load(fd, size);
                rt.with(|app, cx| app.keyboard_state(cx));
            }
            wl_keyboard::Event::Modifiers { mods_depressed, mods_latched, mods_locked, group, .. } => {
                if rt.cx.keymap.modifiers(mods_depressed, mods_latched, mods_locked, group) {
                    rt.with(|app, cx| app.keyboard_state(cx));
                }
            }
            wl_keyboard::Event::Enter { serial, surface, .. } => {
                rt.cx.serial = serial;
                let Some(id) = rt.id_of(&surface) else { return };
                rt.cx.keyboard_on = Some(id);
                if rt.cx.is_window(id) {
                    // Another window of the app: its menus, at once.
                    if rt.cx.last_window.replace(id) != Some(id) {
                        for w in &mut rt.cx.menu_watch {
                            w.due = Some(Instant::now());
                        }
                    }
                }
                rt.with(|app, cx| app.focus(cx, id, true));
            }
            wl_keyboard::Event::Leave { .. } => {
                rt.cx.held = None;
                rt.nav_stop();
                // The releases go to the other window: whoever took a key hears it here.
                for place in std::mem::take(&mut rt.cx.places) {
                    rt.with(|app, cx| app.key_place(cx, place, false));
                }
                if let Some(id) = rt.cx.keyboard_on.take() {
                    rt.with(|app, cx| app.focus(cx, id, false));
                }
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => rt.cx.repeat = (rate, delay),
            wl_keyboard::Event::Key { serial, key, state: WEnum::Value(wl_keyboard::KeyState::Pressed), .. } => {
                rt.cx.serial = serial;
                if let Some(w) = rt.cx.keyboard_on.and_then(|id| rt.cx.win(id)) {
                    w.ui.stage.key();
                }
                let mut taken = false;
                rt.with(|app, cx| taken = app.key_place(cx, key, true));
                if taken {
                    rt.cx.held = None;
                    if !rt.cx.places.contains(&key) {
                        rt.cx.places.push(key);
                    }
                    return;
                }
                let k = rt.cx.keymap.press(key);
                crate::trace::line(|| serde_json::json!({ "t": "key", "code": k.code, "text": k.text(), "ctrl": k.ctrl, "shift": k.shift }));
                let repeat = rt.app.as_ref().is_some_and(|a| a.repeats(&k) || rt.cx.nav.active()) && k.repeats() && rt.cx.repeat.0 > 0;
                rt.cx.held = repeat.then(|| (key, Instant::now() + Duration::from_millis(rt.cx.repeat.1.max(0) as u64)));
                if !rt.nav_key(k) {
                    rt.with(|app, cx| app.key(cx, k));
                } else if k.ch == Some(' ') {
                    // Space pressed something: held down, it would also answer the
                    // question that opened.
                    rt.cx.held = None;
                }
                rt.cx.menu_changed();
            }
            wl_keyboard::Event::Key { key, .. } if rt.cx.places.contains(&key) => {
                rt.cx.places.retain(|p| *p != key);
                rt.with(|app, cx| app.key_place(cx, key, false));
            }
            wl_keyboard::Event::Key { key, .. } if rt.cx.held.is_some_and(|(k, _)| k == key) => {
                rt.cx.held = None;
            }
            _ => {}
        }
    }
}

/// Keeps `AsFd` in scope for apps that return sockets from [`App::fds`].
pub fn fd<T: AsFd>(t: &T) -> BorrowedFd<'_> {
    t.as_fd()
}
