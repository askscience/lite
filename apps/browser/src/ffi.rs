//! The C interface to the Qt shell (qt/shell.h): the shell's functions Rust
//! calls, and Rust's functions the shell calls.
//!
//! Every `lb_*` export runs on the Qt thread and goes through [`with`], which
//! borrows the browser state. A shell call made while the state is borrowed
//! can re-enter (Qt may deliver an event synchronously inside one of our
//! calls); such events are queued and replayed after the outer call, never
//! dropped. `lb_block` and `lb_user_agent` run on Qt WebEngine's IO thread and
//! touch only the thread-safe ad filter.

use std::cell::RefCell;
use std::ffi::{c_char, c_int, CStr, CString};
use std::sync::OnceLock;

use crate::state::{Browser, Event};

pub const CHROME: i32 = 0;
pub const HOME: i32 = 1;
pub const POPUP: i32 = 2;
pub const STATUS: i32 = 3;
/// Not a painted part: the window's own frame (its shadow tile), redrawn on a theme change.
pub const FRAME: i32 = 4;

pub const ENTER: i32 = 0;
pub const LEAVE: i32 = 1;
pub const MOTION: i32 = 2;
pub const PRESS: i32 = 3;
pub const RELEASE: i32 = 4;
pub const SCROLL: i32 = 5;

pub mod v {
    pub const URL: i32 = 0;
    pub const TITLE: i32 = 1;
    pub const LOAD_START: i32 = 2;
    pub const LOAD_PROGRESS: i32 = 3;
    pub const LOAD_DONE: i32 = 4;
    pub const NAV: i32 = 5;
    pub const HOVER: i32 = 6;
    pub const FIND: i32 = 7;
    pub const FULLSCREEN: i32 = 8;
    pub const CLOSE: i32 = 9;
    pub const ICON: i32 = 10;
    pub const AUDIO: i32 = 11;
    pub const CRASH: i32 = 12;
    pub const CONTEXT: i32 = 14;
    pub const CREATED: i32 = 15;
    pub const PRINTED: i32 = 16;
}

#[allow(dead_code)] // Mirrors shell.h: every action the shell knows.
pub mod a {
    pub const BACK: i32 = 0;
    pub const FORWARD: i32 = 1;
    pub const RELOAD: i32 = 2;
    pub const STOP: i32 = 3;
    pub const COPY: i32 = 4;
    pub const PASTE: i32 = 5;
    pub const CUT: i32 = 6;
    pub const SELECT_ALL: i32 = 7;
    pub const FIND_CLEAR: i32 = 8;
    pub const FOCUS: i32 = 10;
    pub const COPY_LINK: i32 = 11;
    pub const OPEN_LINK_TAB: i32 = 12;
    pub const SAVE_LINK: i32 = 13;
}

pub const W_CLOSE: i32 = 0;
pub const W_FULLSCREEN: i32 = 1;
pub const W_MOVE: i32 = 2;
pub const W_RAISE: i32 = 3;
pub const W_TILED: i32 = 4;
pub const W_FLOATS: i32 = 5;

pub const P_MENU: i32 = 0;
pub const P_LIST: i32 = 1;

pub const C_ARROW: i32 = 0;
pub const C_HAND: i32 = 1;
pub const C_TEXT: i32 = 2;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Config {
    pub data_dir: *const c_char,
    pub downloads_dir: *const c_char,
    pub chromium_flags: *const c_char,
    pub app_id: *const c_char,
    pub title: *const c_char,
    pub width: c_int,
    pub height: c_int,
    pub software: c_int,
    pub ua_suffix: *const c_char,
    /// The shadow margin around the card (0 where the compositor draws it).
    pub frame: c_int,
    /// Card corner radius and the height kept free under the page for the bottom corners.
    pub radius: c_int,
}

#[cfg(lite_qt)]
mod sys {
    use super::*;
    extern "C" {
        pub fn lbh_run(argc: c_int, argv: *mut *mut c_char, cfg: *const Config) -> c_int;
        pub fn lbh_graphic(html: *const c_char, width: c_int, height: c_int, fps: c_int, duration: f64, at: f64, png: c_int) -> c_int;
        pub fn lbh_update(surface: c_int, x: f64, y: f64, w: f64, h: f64);
        pub fn lbh_layout(chrome_h: c_int, find_h: c_int);
        pub fn lbh_view_create(id: u32, incognito: c_int);
        pub fn lbh_view_close(id: u32);
        pub fn lbh_view_show(id: i64);
        pub fn lbh_view_load(id: u32, url: *const c_char);
        pub fn lbh_view_act(id: u32, action: c_int);
        pub fn lbh_view_zoom(id: u32, factor: f64);
        pub fn lbh_view_find(id: u32, text: *const c_char, backwards: c_int);
        pub fn lbh_view_js(id: u32, js: *const c_char, token: u64);
        pub fn lbh_view_state(id: u32, state: c_int);
        pub fn lbh_view_print(id: u32, path: *const c_char);
        pub fn lbh_popup(kind: c_int, x: f64, y: f64, w: f64, h: f64);
        pub fn lbh_status(x: f64, y: f64, w: f64, h: f64);
        pub fn lbh_focus(target: c_int);
        pub fn lbh_window(op: c_int);
        pub fn lbh_is_fullscreen() -> c_int;
        pub fn lbh_clip_set(text: *const c_char);
        pub fn lbh_clip_get() -> *mut c_char;
        pub fn lbh_free(p: *mut c_char);
        pub fn lbh_download(id: u32, op: c_int);
        pub fn lbh_cursor(surface: c_int, shape: c_int);
        pub fn lbh_watch_fd(fd: c_int, index: c_int);
        pub fn lbh_timer(ms: c_int);
        pub fn lbh_set_title(title: *const c_char);
        pub fn lbh_page_script(name: *const c_char, source: *const c_char);
        pub fn lbh_quit();
        pub fn lbh_cookies();
    }
}

/// Without Qt (a build with no Qt WebEngine): the calls do nothing.
#[cfg(not(lite_qt))]
#[allow(clippy::missing_safety_doc)]
mod sys {
    use super::*;
    pub unsafe fn lbh_run(_: c_int, _: *mut *mut c_char, _: *const Config) -> c_int {
        eprintln!("lite-browser: built without Qt WebEngine; only --mcp works");
        1
    }
    pub unsafe fn lbh_graphic(_: *const c_char, _: c_int, _: c_int, _: c_int, _: f64, _: f64, _: c_int) -> c_int {
        eprintln!("lite-browser: built without Qt WebEngine; no graphics");
        2
    }
    pub unsafe fn lbh_update(_: c_int, _: f64, _: f64, _: f64, _: f64) {}
    pub unsafe fn lbh_layout(_: c_int, _: c_int) {}
    pub unsafe fn lbh_view_create(_: u32, _: c_int) {}
    pub unsafe fn lbh_view_close(_: u32) {}
    pub unsafe fn lbh_view_show(_: i64) {}
    pub unsafe fn lbh_view_load(_: u32, _: *const c_char) {}
    pub unsafe fn lbh_view_act(_: u32, _: c_int) {}
    pub unsafe fn lbh_view_zoom(_: u32, _: f64) {}
    pub unsafe fn lbh_view_find(_: u32, _: *const c_char, _: c_int) {}
    pub unsafe fn lbh_view_js(_: u32, _: *const c_char, _: u64) {}
    pub unsafe fn lbh_view_state(_: u32, _: c_int) {}
    pub unsafe fn lbh_view_print(_: u32, _: *const c_char) {}
    pub unsafe fn lbh_popup(_: c_int, _: f64, _: f64, _: f64, _: f64) {}
    pub unsafe fn lbh_status(_: f64, _: f64, _: f64, _: f64) {}
    pub unsafe fn lbh_focus(_: c_int) {}
    pub unsafe fn lbh_window(_: c_int) {}
    pub unsafe fn lbh_is_fullscreen() -> c_int {
        0
    }
    pub unsafe fn lbh_clip_set(_: *const c_char) {}
    pub unsafe fn lbh_clip_get() -> *mut c_char {
        std::ptr::null_mut()
    }
    pub unsafe fn lbh_free(_: *mut c_char) {}
    pub unsafe fn lbh_download(_: u32, _: c_int) {}
    pub unsafe fn lbh_cursor(_: c_int, _: c_int) {}
    pub unsafe fn lbh_watch_fd(_: c_int, _: c_int) {}
    pub unsafe fn lbh_timer(_: c_int) {}
    pub unsafe fn lbh_set_title(_: *const c_char) {}
    #[allow(dead_code)]
    pub unsafe fn lbh_page_script(_: *const c_char, _: *const c_char) {}
    pub unsafe fn lbh_quit() {}
    pub unsafe fn lbh_cookies() {}
}

fn cs(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

/// Draws one HTML graphic to stdout ([`crate::graphic`]); its exit code.
pub fn graphic(html: &std::ffi::CStr, (width, height, fps): (i32, i32, i32), duration: f64, at: f64, png: bool) -> i32 {
    // SAFETY: the page outlives the call, which only reads it.
    unsafe { sys::lbh_graphic(html.as_ptr(), width, height, fps, duration, at, png as c_int) }
}

/// LITE_BROWSER_DEBUG: the shell's events on stderr.
pub fn debug() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LITE_BROWSER_DEBUG").is_some())
}

// ---- safe wrappers around the shell's functions ----

/// Runs the Qt shell. Switches (`--name=value`) on the command line go to Qt
/// and Chromium as they are.
/// Runs the shell. Qt WebEngine hands Chromium only the switches after
/// `--webEngineArgs` (`flags`, then the user's own `--` switches), and none of
/// them when QTWEBENGINE_CHROMIUM_FLAGS is set: then `flags` join that instead.
pub fn run(cfg: &Config, flags: &[String]) -> i32 {
    let mut args: Vec<CString> = std::env::args().take(1).map(|a| cs(&a)).collect();
    let user: Vec<String> = std::env::args().skip(1).filter(|a| a.starts_with("--") && a != "--webEngineArgs").collect();
    let env = std::env::var("QTWEBENGINE_CHROMIUM_FLAGS").ok().filter(|v| !v.trim().is_empty());
    let joined;
    let mut cfg = *cfg;
    if let Some(env) = env {
        joined = cs(&format!("{env} {}", flags.join(" ")));
        std::env::remove_var("QTWEBENGINE_CHROMIUM_FLAGS");
        cfg.chromium_flags = joined.as_ptr();
        if !user.is_empty() {
            eprintln!("lite-browser: QTWEBENGINE_CHROMIUM_FLAGS is set, so Qt ignores the switches on the command line");
        }
    } else {
        args.push(cs("--webEngineArgs"));
        args.extend(flags.iter().chain(user.iter()).map(|a| cs(a)));
    }
    let cfg = &cfg;
    let mut argv: Vec<*mut c_char> = args.iter().map(|a| a.as_ptr() as *mut c_char).collect();
    argv.push(std::ptr::null_mut());
    unsafe { sys::lbh_run(args.len() as c_int, argv.as_mut_ptr(), cfg) }
}
pub fn update(surface: i32, r: (f32, f32, f32, f32)) {
    unsafe { sys::lbh_update(surface, r.0 as f64, r.1 as f64, r.2 as f64, r.3 as f64) }
}
pub fn update_all(surface: i32) {
    unsafe { sys::lbh_update(surface, 0.0, 0.0, 0.0, 0.0) }
}
pub fn layout(chrome_h: f32, find_h: f32) {
    unsafe { sys::lbh_layout(chrome_h as c_int, find_h as c_int) }
}
pub fn view_create(id: u32, incognito: bool) {
    unsafe { sys::lbh_view_create(id, incognito as c_int) }
}
pub fn view_close(id: u32) {
    unsafe { sys::lbh_view_close(id) }
}
pub fn view_show(id: Option<u32>) {
    unsafe { sys::lbh_view_show(id.map_or(-1, |i| i as i64)) }
}
pub fn view_load(id: u32, url: &str) {
    let u = cs(url);
    unsafe { sys::lbh_view_load(id, u.as_ptr()) }
}
pub fn view_act(id: u32, action: i32) {
    unsafe { sys::lbh_view_act(id, action) }
}
pub fn view_zoom(id: u32, factor: f64) {
    unsafe { sys::lbh_view_zoom(id, factor) }
}
pub fn view_find(id: u32, text: &str, backwards: bool) {
    let t = cs(text);
    unsafe { sys::lbh_view_find(id, t.as_ptr(), backwards as c_int) }
}
pub fn view_js(id: u32, js: &str, token: u64) {
    let j = cs(js);
    unsafe { sys::lbh_view_js(id, j.as_ptr(), token) }
}
pub fn view_state(id: u32, state: i32) {
    unsafe { sys::lbh_view_state(id, state) }
}
pub fn view_print(id: u32, path: &str) {
    let p = cs(path);
    unsafe { sys::lbh_view_print(id, p.as_ptr()) }
}
/// A script every page runs from its creation on (None takes it away).
pub fn page_script(name: &str, source: Option<&str>) {
    let n = cs(name);
    let s = source.map(cs);
    unsafe { sys::lbh_page_script(n.as_ptr(), s.as_ref().map_or(std::ptr::null(), |s| s.as_ptr())) }
}
pub fn popup(kind: i32, r: Option<(f32, f32, f32, f32)>) {
    let r = r.unwrap_or((0.0, 0.0, 0.0, 0.0));
    unsafe { sys::lbh_popup(kind, r.0 as f64, r.1 as f64, r.2 as f64, r.3 as f64) }
}
pub fn status(r: Option<(f32, f32, f32, f32)>) {
    if debug() {
        eprintln!("lite-browser: status {r:?}");
    }
    let r = r.unwrap_or((0.0, 0.0, 0.0, 0.0));
    unsafe { sys::lbh_status(r.0 as f64, r.1 as f64, r.2 as f64, r.3 as f64) }
}
pub fn focus(page: bool) {
    unsafe { sys::lbh_focus(page as c_int) }
}
pub fn window(op: i32) {
    unsafe { sys::lbh_window(op) }
}
pub fn is_fullscreen() -> bool {
    unsafe { sys::lbh_is_fullscreen() != 0 }
}
pub fn clip_set(text: &str) {
    let t = cs(text);
    unsafe { sys::lbh_clip_set(t.as_ptr()) }
}
pub fn clip_get() -> String {
    unsafe {
        let p = sys::lbh_clip_get();
        if p.is_null() {
            return String::new();
        }
        let s = CStr::from_ptr(p).to_string_lossy().into_owned();
        sys::lbh_free(p);
        s
    }
}
pub fn download(id: u32, op: i32) {
    unsafe { sys::lbh_download(id, op) }
}
pub fn cursor(surface: i32, shape: i32) {
    unsafe { sys::lbh_cursor(surface, shape) }
}
pub fn watch_fd(fd: i32, index: i32) {
    unsafe { sys::lbh_watch_fd(fd, index) }
}
pub fn timer(ms: i32) {
    unsafe { sys::lbh_timer(ms) }
}
pub fn set_title(title: &str) {
    let t = cs(title);
    unsafe { sys::lbh_set_title(t.as_ptr()) }
}
/// Lays down this session's cookies for lite-sync.
pub fn cookies() {
    unsafe { sys::lbh_cookies() }
}
#[allow(dead_code)]
pub fn quit() {
    unsafe { sys::lbh_quit() }
}

// ---- the state and the exports ----

thread_local! {
    static STATE: RefCell<Option<Browser>> = const { RefCell::new(None) };
    static QUEUE: RefCell<Vec<Event>> = const { RefCell::new(Vec::new()) };
}

/// Installs the browser state (before the shell starts).
pub fn install(b: Browser) {
    STATE.with(|s| *s.borrow_mut() = Some(b));
}

/// Runs `f` on the state; `None` when it is borrowed (a re-entrant call).
fn try_with<T>(f: impl FnOnce(&mut Browser) -> T) -> Option<T> {
    STATE.with(|s| {
        let mut g = s.try_borrow_mut().ok()?;
        let b = g.as_mut()?;
        Some(lite_ui::hosted::turn(|| f(b)))
    })
}

/// Delivers `ev` now, or after the call in progress.
fn dispatch(ev: Event) {
    let ev = match STATE.with(|s| s.try_borrow_mut().is_ok()) {
        true => ev,
        false => {
            QUEUE.with(|q| q.borrow_mut().push(ev));
            return;
        }
    };
    try_with(|b| b.event(ev));
    loop {
        let next = QUEUE.with(|q| {
            let mut q = q.borrow_mut();
            if q.is_empty() {
                None
            } else {
                Some(q.remove(0))
            }
        });
        let Some(ev) = next else { break };
        try_with(|b| b.event(ev));
    }
    try_with(|b| b.after_event());
}

unsafe fn text(p: *const c_char) -> String {
    if p.is_null() {
        String::new()
    } else {
        CStr::from_ptr(p).to_string_lossy().into_owned()
    }
}

#[no_mangle]
pub unsafe extern "C" fn lb_paint(
    surface: c_int,
    w: c_int,
    h: c_int,
    scale: f64,
    rx: f64,
    ry: f64,
    rw: f64,
    rh: f64,
    dev_w: *mut c_int,
    dev_h: *mut c_int,
    stride: *mut c_int,
) -> *const u8 {
    let out = try_with(|b| {
        let buf = b.paint(surface, (w.max(1) as u32, h.max(1) as u32), scale as f32, (rx as f32, ry as f32, rw as f32, rh as f32));
        let (dw, dh) = buf.device_size();
        (buf.data().as_ptr(), dw as c_int, dh as c_int, buf.stride() as c_int)
    });
    match out {
        Some((p, dw, dh, st)) => {
            *dev_w = dw;
            *dev_h = dh;
            *stride = st;
            p
        }
        None => std::ptr::null(),
    }
}

#[no_mangle]
pub extern "C" fn lb_pointer(surface: c_int, kind: c_int, x: f64, y: f64, button: c_int) {
    dispatch(Event::Pointer { surface, kind, x: x as f32, y: y as f32, button: button as u32 });
}

#[no_mangle]
pub extern "C" fn lb_key(surface: c_int, code: u32, ch: u32, letter: u32, ctrl: c_int, shift: c_int, alt: c_int) -> c_int {
    let key = lite_ui::Key {
        code,
        ch: char::from_u32(ch).filter(|c| *c != '\0'),
        letter: char::from_u32(letter).filter(|c| *c != '\0').map(|c| c.to_ascii_lowercase()),
        ctrl: ctrl != 0,
        shift: shift != 0,
        alt: alt != 0,
    };
    if surface < 0 {
        // A key typed in the page: answered at once (the shell eats it when used).
        let used = try_with(|b| b.page_key(key)).unwrap_or(false);
        try_with(|b| b.after_event());
        return used as c_int;
    }
    dispatch(Event::Key { surface, key });
    1
}

#[no_mangle]
pub extern "C" fn lb_focus(surface: c_int, on: c_int) {
    dispatch(Event::Focus { surface, on: on != 0 });
}

#[no_mangle]
pub extern "C" fn lb_resize(w: c_int, h: c_int, scale: f64, framed: c_int) {
    dispatch(Event::Resize { w: w as f32, h: h as f32, scale: scale as f32, framed: framed != 0 });
}

/// The edge that resizes the window at (`x`, `y`) of its card
/// ([`lite_ui::edges`]), as Qt's edge flags; 0 for none.
#[no_mangle]
pub extern "C" fn lb_edge(w: c_int, h: c_int, framed: c_int, x: f64, y: f64) -> c_int {
    use lite_ui::edges::{at, Band};
    let band = if framed != 0 { Band::AROUND } else { Band::WITHIN };
    let (x, y) = (x as f32, y as f32);
    let Some(e) = at((w as f32, h as f32), lite_ui::hosted::frame_radius() as f32, band, x, y) else { return 0 };
    // The window controls keep their clicks.
    if try_with(|b| crate::bar::on_controls(b, x, y)).unwrap_or(false) {
        return 0;
    }
    let (across, down) = e.sides();
    let mut q = 0;
    q |= if down < 0 { 1 } else { 0 };
    q |= if across < 0 { 2 } else { 0 };
    q |= if across > 0 { 4 } else { 0 };
    q |= if down > 0 { 8 } else { 0 };
    q
}

/// The outer size a window asking for `want_w`×`want_h` (card and shadow,
/// logical pixels) gets on a `screen_w`×`screen_h` output: lite-ui's rule
/// (`lite_ui::app::fit_window`: clear of the top bar, a small gap around).
#[no_mangle]
pub unsafe extern "C" fn lb_fit_window(want_w: c_int, want_h: c_int, screen_w: c_int, screen_h: c_int, w: *mut c_int, h: *mut c_int) {
    let (fw, fh) = lite_ui::app::fit_window((want_w.max(1) as u32, want_h.max(1) as u32), (screen_w.max(0) as u32, screen_h.max(0) as u32));
    *w = fw as c_int;
    *h = fh as c_int;
}

/// The window frame's nine-piece tile ([`lite_ui::hosted::frame_tile`]) at `scale`.
#[no_mangle]
pub unsafe extern "C" fn lb_frame_tile(scale: f64, dev_w: *mut c_int, dev_h: *mut c_int, stride: *mut c_int, corner: *mut c_int) -> *const u8 {
    let out = try_with(|b| {
        let t = b.frame_tile(scale as f32);
        let (dw, dh) = t.device_size();
        (t.data().as_ptr(), dw as c_int, dh as c_int, t.stride() as c_int)
    });
    match out {
        Some((p, dw, dh, st)) => {
            *dev_w = dw;
            *dev_h = dh;
            *stride = st;
            *corner = lite_ui::hosted::frame_corner() as c_int;
            p
        }
        None => std::ptr::null(),
    }
}

#[no_mangle]
pub unsafe extern "C" fn lb_view_event(id: u32, kind: c_int, t: *const c_char, num: f64) {
    if debug() {
        eprintln!("lite-browser: view {id} event {kind} {:?} {num}", text(t));
    }
    dispatch(Event::View { id, kind, text: text(t), num });
}

#[no_mangle]
pub unsafe extern "C" fn lb_new_tab(opener: u32, url: *const c_char, background: c_int) -> u32 {
    let url = text(url);
    let id = try_with(|b| b.new_tab_for_page(opener, &url, background != 0)).unwrap_or(0);
    try_with(|b| b.after_event());
    id
}

#[no_mangle]
pub unsafe extern "C" fn lb_download(_id: u32, json: *const c_char) {
    dispatch(Event::Download(text(json)));
}

#[no_mangle]
pub unsafe extern "C" fn lb_js_result(token: u64, t: *const c_char) {
    dispatch(Event::Js { token, text: text(t) });
}

#[no_mangle]
pub extern "C" fn lb_fd_ready(index: c_int) {
    dispatch(Event::Fd(index));
}

#[no_mangle]
pub extern "C" fn lb_tick() {
    dispatch(Event::Tick);
}

#[no_mangle]
pub extern "C" fn lb_closing() {
    dispatch(Event::Closing);
}

#[no_mangle]
pub extern "C" fn lb_started() {
    dispatch(Event::Started);
}

#[no_mangle]
pub unsafe extern "C" fn lb_block(url: *const c_char, first_party: *const c_char, resource_type: c_int, method: *const c_char) -> c_int {
    if url.is_null() {
        return 0;
    }
    let url = CStr::from_ptr(url).to_str().unwrap_or("");
    let fp = if first_party.is_null() { "" } else { CStr::from_ptr(first_party).to_str().unwrap_or("") };
    let method = if method.is_null() { "GET" } else { CStr::from_ptr(method).to_str().unwrap_or("GET") };
    lite_browser_core::filter::is_blocked(url, fp, resource_type, method) as c_int
}

#[no_mangle]
pub unsafe extern "C" fn lb_user_agent(host: *const c_char) -> *const c_char {
    static UA: OnceLock<CString> = OnceLock::new();
    if host.is_null() {
        return std::ptr::null();
    }
    let host = CStr::from_ptr(host).to_str().unwrap_or("");
    match lite_browser_core::filter::user_agent_override(host) {
        Some(ua) => UA.get_or_init(|| cs(ua)).as_ptr(),
        None => std::ptr::null(),
    }
}
