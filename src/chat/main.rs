//! aura-chat: a chat with any OpenAI-compatible service, for the aura-lite session.
//!
//! It lives docked on the left edge (a wlr-layer-shell panel that pushes windows
//! aside) or detached as a normal window, drawn on the CPU like aura-lite. The
//! answer streams in through curl (see api.rs).
//!
//! `aura-chat` runs it hidden; `aura-chat toggle|show|hide` drives the running one
//! (and starts it shown when none is running).

mod api;
mod conf;
mod md;
#[path = "../draw.rs"]
mod draw;
#[allow(dead_code)]
#[path = "../icons.rs"]
mod icons;
#[path = "../text.rs"]
mod text;

use std::collections::HashMap;
use std::io::Write;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixDatagram;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use kbvm::lookup::LookupTable;
use kbvm::{GroupIndex, Keycode, ModifierMask};
use memmap2::MmapMut;
use resvg::tiny_skia::{Color, Pixmap};
use rustix::event::{poll, PollFd, PollFlags};
use wayland_client::{
    delegate_noop, event_created_child,
    globals::{registry_queue_init, GlobalListContents},
    protocol::{
        wl_buffer::{self, WlBuffer},
        wl_compositor::WlCompositor,
        wl_data_device::{self, WlDataDevice},
        wl_data_device_manager::WlDataDeviceManager,
        wl_data_offer::{self, WlDataOffer},
        wl_data_source::{self, WlDataSource},
        wl_keyboard::{self, WlKeyboard},
        wl_pointer::{self, WlPointer},
        wl_registry::WlRegistry,
        wl_seat::{self, WlSeat},
        wl_shm::{self, WlShm},
        wl_shm_pool::WlShmPool,
        wl_surface::WlSurface,
    },
    Connection, Dispatch, Proxy, QueueHandle, WEnum,
};
use wayland_protocols::wp::cursor_shape::v1::client::{
    wp_cursor_shape_device_v1::{self, WpCursorShapeDeviceV1},
    wp_cursor_shape_manager_v1::WpCursorShapeManagerV1,
};
use wayland_protocols::xdg::shell::client::{
    xdg_surface::{self, XdgSurface},
    xdg_toplevel::{self, XdgToplevel},
    xdg_wm_base::{self, XdgWmBase},
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{self, Anchor, KeyboardInteractivity, ZwlrLayerSurfaceV1},
};

use conf::{Conf, Msg, Role};
use draw::{fill_circle, fill_rect, fill_rrect, rgba};
use text::{Text, Weight};

type R = (f32, f32, f32, f32);

const PANEL_W: u32 = 360;
const WIN_W: u32 = 460;
const WIN_H: u32 = 560;
const HEADER: f32 = 46.0;
const PAD: f32 = 12.0;
/// Padding inside a message bubble.
const BPAD: f32 = 10.0;
const SIZE: f32 = 14.0;
const LH: f32 = 20.0;
const FRAME: Duration = Duration::from_millis(50);

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;

// Real modifier bits as sway's keymaps lay them out.
const MOD_SHIFT: u32 = 1;
const MOD_CTRL: u32 = 4;

fn fg() -> Color {
    rgba(232, 235, 242, 1.0)
}
fn dim() -> Color {
    rgba(150, 158, 175, 1.0)
}
fn accent() -> Color {
    rgba(111, 168, 255, 1.0)
}
fn bg() -> Color {
    rgba(20, 23, 32, 1.0)
}

fn inside(r: R, x: f32, y: f32) -> bool {
    x >= r.0 && y >= r.1 && x < r.0 + r.2 && y < r.1 + r.3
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
    fn t(self, key: &str) -> &'static str {
        let it = self == Lang::It;
        match key {
            "title" => "Chat",
            "placeholder" => if it { "Scrivi un messaggio" } else { "Write a message" },
            "empty" => if it { "Chiedi qualcosa" } else { "Ask anything" },
            "configure" => if it { "Configura il servizio" } else { "Set up the service" },
            "settings" => if it { "Servizio" } else { "Service" },
            "base" => if it { "Indirizzo API" } else { "API address" },
            "key" => if it { "Chiave API" } else { "API key" },
            "model" => if it { "Modello" } else { "Model" },
            "models" => if it { "Modelli disponibili" } else { "Available models" },
            "loading" => if it { "Caricamento…" } else { "Loading…" },
            "no_models" => if it { "Nessun modello trovato" } else { "No models found" },
            "copied" => if it { "Copiato" } else { "Copied" },
            "link_copied" => if it { "Link copiato" } else { "Link copied" },
            "empty_answer" => if it { "Risposta vuota" } else { "Empty answer" },
            "no_curl" => if it { "Manca curl: installa il pacchetto curl" } else { "curl is missing: install curl" },
            _ => "",
        }
    }
}

// ---------- surfaces ----------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Place {
    Hidden,
    Docked,
    Window,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum View {
    Chat,
    Settings,
}

enum Shell {
    Layer(ZwlrLayerSurfaceV1),
    Xdg(XdgSurface, XdgToplevel),
}

struct Buf {
    wl: WlBuffer,
    map: MmapMut,
    w: u32,
    h: u32,
    busy: bool,
}

struct Surf {
    wl: WlSurface,
    shell: Shell,
    gen: u32,
    w: u32,
    h: u32,
    /// Size from the last xdg_toplevel.configure, applied on xdg_surface.configure.
    pending: (u32, u32),
    configured: bool,
    bufs: Vec<Buf>,
}

impl Surf {
    fn destroy(self) {
        for b in self.bufs {
            b.wl.destroy();
        }
        match self.shell {
            Shell::Layer(l) => l.destroy(),
            Shell::Xdg(s, t) => {
                t.destroy();
                s.destroy();
            }
        }
        self.wl.destroy();
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    New,
    OpenSettings,
    Back,
    Detach,
    Close,
    Send,
    Stop,
    Input,
    Field(usize),
    Model(usize),
    Reload,
    Copy(usize),
    Configure,
    /// A link in answer `.0`, number `.1` of its links.
    Link(usize, u16),
}

/// An answer laid out for drawing.
struct Answer {
    lines: Vec<md::Line>,
    height: f32,
    links: Vec<String>,
}

enum Body {
    Plain(Vec<String>),
    Md(Rc<Answer>),
}

struct State {
    qh: QueueHandle<State>,
    compositor: WlCompositor,
    shm: WlShm,
    layer_shell: Option<ZwlrLayerShellV1>,
    wm_base: Option<XdgWmBase>,
    cursor_mgr: Option<WpCursorShapeManagerV1>,
    cursor_dev: Option<WpCursorShapeDeviceV1>,
    pointer: Option<WlPointer>,
    keyboard: Option<WlKeyboard>,
    data_mgr: Option<WlDataDeviceManager>,
    data_dev: Option<WlDataDevice>,
    offers: Vec<(WlDataOffer, Vec<String>)>,
    selection: Option<WlDataOffer>,
    source: Option<(WlDataSource, String)>,
    paste: Option<(OwnedFd, Vec<u8>)>,

    surf: Option<Surf>,
    gen: u32,
    place: Place,
    view: View,
    dirty: bool,
    last_render: Instant,
    pixmap: Option<Pixmap>,

    text: Text,
    widths: HashMap<(char, Weight, u32), f32>,
    md_cache: HashMap<usize, ((u64, u32), Rc<Answer>)>,
    lang: Lang,
    conf: Conf,
    conf_dirty: bool,

    msgs: Vec<Msg>,
    input: String,
    cur: usize,
    /// Distance in pixels of the view from the bottom of the conversation.
    scroll: f32,
    max_scroll: f32,
    field: usize,
    models: Vec<String>,
    models_note: Option<String>,
    models_scroll: f32,
    job: Option<api::Job>,
    mjob: Option<api::Job>,
    toast: Option<(String, Instant)>,

    hits: Vec<(R, Hit)>,
    hover: Option<Hit>,
    msg_rects: Vec<(R, usize)>,
    hover_msg: Option<usize>,
    px: f32,
    py: f32,
    serial: u32,

    lookup: Option<LookupTable>,
    mods: u32,
    group: u32,
    kb_focus: bool,
    repeat: (i32, i32),
    held: Option<(u32, Instant)>,
}

impl State {
    fn mark(&mut self) {
        self.dirty = true;
    }

    // ----- show, hide, detach -----

    fn show(&mut self) {
        if self.place != Place::Hidden {
            return;
        }
        let want = if self.conf.detached || self.layer_shell.is_none() { Place::Window } else { Place::Docked };
        self.create(want);
    }

    fn hide(&mut self) {
        if let Some(s) = self.surf.take() {
            s.destroy();
        }
        self.place = Place::Hidden;
        self.held = None;
        self.kb_focus = false;
        self.pixmap = None;
        self.save_conf();
    }

    fn toggle(&mut self) {
        if self.place == Place::Hidden { self.show() } else { self.hide() }
    }

    fn create(&mut self, place: Place) {
        if let Some(s) = self.surf.take() {
            s.destroy();
        }
        self.gen += 1;
        let wl = self.compositor.create_surface(&self.qh, ());
        let shell = match (place, &self.layer_shell, &self.wm_base) {
            (Place::Docked, Some(ls), _) => {
                let l = ls.get_layer_surface(&wl, None, Layer::Top, "aura-chat".into(), &self.qh, ());
                l.set_anchor(Anchor::Top | Anchor::Bottom | Anchor::Left);
                l.set_size(PANEL_W, 0);
                l.set_exclusive_zone(PANEL_W as i32);
                l.set_keyboard_interactivity(if ls.version() >= 4 {
                    KeyboardInteractivity::OnDemand
                } else {
                    KeyboardInteractivity::Exclusive
                });
                Shell::Layer(l)
            }
            (_, _, Some(wm)) => {
                let xs = wm.get_xdg_surface(&wl, &self.qh, ());
                let top = xs.get_toplevel(&self.qh, ());
                top.set_title("Chat".into());
                top.set_app_id("aura-chat".into());
                top.set_min_size(300, 320);
                Shell::Xdg(xs, top)
            }
            _ => return,
        };
        wl.commit();
        let place = if matches!(shell, Shell::Layer(_)) { Place::Docked } else { Place::Window };
        self.surf = Some(Surf { wl, shell, gen: self.gen, w: 0, h: 0, pending: (0, 0), configured: false, bufs: Vec::new() });
        self.place = place;
        self.pixmap = None;
        self.mark();
    }

    fn detach_toggle(&mut self) {
        let to = if self.place == Place::Docked { Place::Window } else { Place::Docked };
        if to == Place::Docked && self.layer_shell.is_none() {
            return;
        }
        self.conf.detached = to == Place::Window;
        self.conf_dirty = true;
        self.save_conf();
        self.create(to);
    }

    fn save_conf(&mut self) {
        if self.conf_dirty {
            self.conf.save();
            self.conf_dirty = false;
        }
    }

    // ----- text measuring -----

    fn cw(&mut self, c: char, size: f32, w: Weight) -> f32 {
        let key = (c, w, (size * 4.0) as u32);
        if let Some(v) = self.widths.get(&key) {
            return *v;
        }
        let mut b = [0u8; 4];
        let v = self.text.width(c.encode_utf8(&mut b), size, w);
        self.widths.insert(key, v);
        v
    }

    fn sw(&mut self, s: &str, size: f32, w: Weight) -> f32 {
        s.chars().map(|c| self.cw(c, size, w)).sum()
    }

    /// Wraps `s` to `maxw`: contiguous byte ranges, one per line, covering all of `s`.
    fn wrap(&mut self, s: &str, size: f32, w: Weight, maxw: f32) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        let (mut start, mut x, mut space) = (0usize, 0.0f32, None::<usize>);
        for (i, c) in s.char_indices() {
            if c == '\n' {
                out.push((start, i + 1));
                start = i + 1;
                x = 0.0;
                space = None;
                continue;
            }
            let cw = self.cw(c, size, w);
            if x + cw > maxw && i > start {
                match space.filter(|&sp| sp > start && sp <= i) {
                    Some(sp) => {
                        out.push((start, sp));
                        start = sp;
                        x = self.sw(&s[sp..i], size, w);
                    }
                    None => {
                        out.push((start, i));
                        start = i;
                        x = 0.0;
                    }
                }
                space = None;
            }
            x += cw;
            if c == ' ' {
                space = Some(i + 1);
            }
        }
        out.push((start, s.len()));
        out
    }

    /// A question or an error: plain text, wrapped.
    fn plain_lines(&mut self, text: &str, maxw: f32) -> Vec<String> {
        let ranges = self.wrap(text, SIZE, Weight::Regular, maxw);
        ranges.into_iter().map(|(a, b)| text[a..b].trim_end_matches('\n').to_string()).collect()
    }

    /// The laid-out Markdown of answer `i`, cached by its text and the width.
    fn answer_layout(&mut self, i: usize, maxw: f32) -> Rc<Answer> {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.msgs[i].content.hash(&mut h);
        let key = (h.finish(), maxw as u32);
        if let Some((k, a)) = self.md_cache.get(&i) {
            if *k == key {
                return a.clone();
            }
        }
        let doc = md::parse(&self.msgs[i].content);
        let text = &self.text;
        let widths = &mut self.widths;
        let mut m = |s: &str, size: f32, w: Weight| -> f32 {
            s.chars()
                .map(|c| {
                    *widths.entry((c, w, (size * 4.0) as u32)).or_insert_with(|| {
                        let mut b = [0u8; 4];
                        text.width(c.encode_utf8(&mut b), size, w)
                    })
                })
                .sum()
        };
        let (lines, height) = md::layout(&doc, maxw, &mut m);
        let a = Rc::new(Answer { lines, height: height.max(LH), links: doc.links });
        self.md_cache.insert(i, (key, a.clone()));
        a
    }

    /// Draws a laid-out answer with its top left corner at (ox, oy).
    fn paint_answer(&mut self, pm: &mut Pixmap, a: &Answer, i: usize, ox: f32, oy: f32, maxw: f32, clip: (f32, f32)) {
        let code_c = rgba(190, 220, 255, 1.0);
        for line in &a.lines {
            let ly = oy + line.y;
            if ly + line.h < clip.0 || ly > clip.1 {
                continue;
            }
            for q in 0..line.quote {
                fill_rect(pm, ox + q as f32 * 14.0 + 1.0, ly, 3.0, line.h, rgba(111, 168, 255, 0.45));
            }
            let in_code = matches!(line.deco, md::Deco::Code { .. });
            match line.deco {
                md::Deco::Code { first, last, x } => {
                    let top = if first { 2.0 } else { 0.0 };
                    let bot = if last { 2.0 } else { 0.0 };
                    fill_rect(pm, ox + x, ly + top, maxw - x, line.h - top - bot, rgba(0, 0, 0, 0.32));
                }
                md::Deco::Rule { x } => fill_rect(pm, ox + x, ly + 7.0, maxw - x, 1.0, rgba(255, 255, 255, 0.18)),
                md::Deco::Table { top, head, x, w } => {
                    if head {
                        fill_rect(pm, ox + x, ly, w, line.h, rgba(255, 255, 255, 0.06));
                    }
                    if top {
                        fill_rect(pm, ox + x, ly, w, 1.0, rgba(255, 255, 255, 0.16));
                    }
                }
                md::Deco::None => {}
            }
            if let Some(mk) = &line.marker {
                self.text.draw(pm, &mk.text, ox + mk.x, ly + line.base, md::SIZE, Weight::Regular, dim());
            }
            for f in &line.frags {
                let st = f.style;
                let size = st.size();
                let (fx, base) = (ox + f.x, ly + line.base);
                if st.mono && !in_code {
                    fill_rrect(pm, fx - 3.0, ly + 2.0, f.w + 6.0, line.h - 4.0, 4.0, rgba(255, 255, 255, 0.09));
                }
                let color = if st.link.is_some() {
                    accent()
                } else if st.dim {
                    dim()
                } else if st.mono {
                    code_c
                } else {
                    fg()
                };
                self.text.draw(pm, &f.text, fx, base, size, st.weight(), color);
                if st.strike {
                    fill_rect(pm, fx, base - size * 0.3, f.w, 1.2, color);
                }
                if let Some(li) = st.link {
                    fill_rect(pm, fx, base + 2.0, f.w, 1.0, rgba(111, 168, 255, 0.55));
                    self.hits.push(((fx, ly, f.w, line.h), Hit::Link(i, li)));
                }
            }
        }
    }

    // ----- painting -----

    fn icon_button(&mut self, pm: &mut Pixmap, r: R, hit: Hit) {
        if self.hover == Some(hit) {
            fill_rrect(pm, r.0, r.1, r.2, r.3, 8.0, rgba(255, 255, 255, 0.10));
        }
        self.hits.push((r, hit));
    }

    fn paint(&mut self, pm: &mut Pixmap) {
        pm.fill(bg());
        self.hits.clear();
        self.msg_rects.clear();
        match self.view {
            View::Chat => self.paint_chat(pm),
            View::Settings => self.paint_settings(pm),
        }
        if self.place == Place::Docked {
            let (w, h) = (pm.width() as f32, pm.height() as f32);
            fill_rect(pm, w - 1.0, 0.0, 1.0, h, rgba(255, 255, 255, 0.08));
        }
    }

    fn paint_header(&mut self, pm: &mut Pixmap, title: &str, sub: Option<String>, back: bool) {
        let w = pm.width() as f32;
        fill_rect(pm, 0.0, 0.0, w, HEADER, bg());
        fill_rect(pm, 0.0, HEADER - 1.0, w, 1.0, rgba(255, 255, 255, 0.06));
        let mut x = PAD;
        if back {
            let r = (6.0, 8.0, 30.0, 30.0);
            self.icon_button(pm, r, Hit::Back);
            icons::back(pm, r.0 + 15.0, r.1 + 15.0, 20.0, fg());
            x = 40.0;
        }
        // Buttons from the right: close, detach/attach, settings, new chat.
        let mut bx = w - 6.0 - 30.0;
        let mut right: Vec<Hit> = vec![Hit::Close];
        if self.layer_shell.is_some() {
            right.push(Hit::Detach);
        }
        if !back {
            right.push(Hit::OpenSettings);
            right.push(Hit::New);
        }
        for h in right {
            let r = (bx, 8.0, 30.0, 30.0);
            self.icon_button(pm, r, h);
            let (cx, cy) = (r.0 + 15.0, r.1 + 15.0);
            match h {
                Hit::Close => icons::close(pm, cx, cy, 20.0, fg()),
                Hit::Detach => icons::detach(pm, cx, cy, 18.0, fg(), self.place == Place::Docked),
                Hit::OpenSettings => icons::gear(pm, cx, cy, 18.0, fg(), if self.hover == Some(h) { rgba(52, 55, 64, 1.0) } else { bg() }),
                Hit::New => icons::plus(pm, cx, cy, 20.0, fg()),
                _ => {}
            }
            bx -= 32.0;
        }
        let tmax = bx + 30.0 - x - 6.0;
        self.text.draw(pm, title, x, if sub.is_some() { 21.0 } else { 28.0 }, 15.0, Weight::Medium, fg());
        if let Some(sub) = sub {
            let s = self.text.fit(&sub, 11.5, Weight::Regular, tmax);
            self.text.draw(pm, &s, x, 37.0, 11.5, Weight::Regular, dim());
        }
    }

    fn input_lines(&mut self, maxw: f32) -> Vec<(usize, usize)> {
        let s = self.input.clone();
        self.wrap(&s, SIZE, Weight::Regular, maxw)
    }

    fn paint_chat(&mut self, pm: &mut Pixmap) {
        let (w, h) = (pm.width() as f32, pm.height() as f32);
        let streaming = self.job.is_some();

        // Input box geometry first: the conversation fills the space above it.
        let iw = w - 2.0 * PAD - 44.0;
        let tmax = iw - 24.0;
        let lines = self.input_lines(tmax);
        let cur_line = lines.iter().position(|&(s, e)| self.cur >= s && (self.cur < e || e == self.input.len())).unwrap_or(0);
        let vis = lines.len().min(6);
        let first = cur_line.saturating_sub(vis - 1).min(lines.len() - vis);
        let ih = vis as f32 * LH + 18.0;
        let iy = h - PAD - ih;
        let area = (0.0, HEADER, w, iy - 8.0 - HEADER);

        // Conversation.
        let full = w - 2.0 * PAD;
        let mut blocks: Vec<(usize, Body, f32, f32)> = Vec::new(); // (msg, body, bubble width, height)
        for i in 0..self.msgs.len() {
            let role = self.msgs[i].role;
            if role == Role::Assistant {
                let a = self.answer_layout(i, full - 2.0 * BPAD);
                let bh = a.height + 2.0 * BPAD;
                blocks.push((i, Body::Md(a), full, bh));
                continue;
            }
            let maxw = if role == Role::User { full * 0.82 - 2.0 * BPAD } else { full - 2.0 * BPAD };
            let content = self.msgs[i].content.clone();
            let lines = self.plain_lines(&content, maxw);
            let bw = if role == Role::User {
                let widest = lines.iter().map(|t| self.sw(t, SIZE, Weight::Regular)).fold(0.0f32, f32::max);
                (widest + 2.0 * BPAD).min(full * 0.82).max(40.0)
            } else {
                full
            };
            let bh = lines.len() as f32 * LH + 2.0 * BPAD;
            blocks.push((i, Body::Plain(lines), bw, bh));
        }
        let gap = 10.0;
        let total: f32 = blocks.iter().map(|b| b.3 + gap).sum::<f32>() + gap;
        self.max_scroll = (total - area.3).max(0.0);
        self.scroll = self.scroll.clamp(0.0, self.max_scroll);
        let mut y = if total <= area.3 { area.1 + gap } else { area.1 + area.3 - total + gap + self.scroll };
        let n = blocks.len();
        for (bi, (i, body, bw, bh)) in blocks.into_iter().enumerate() {
            let role = self.msgs[i].role;
            if y + bh >= area.1 && y <= area.1 + area.3 {
                let bx = if role == Role::User { w - PAD - bw } else { PAD };
                let (fill, tc) = match role {
                    Role::User => (rgba(48, 78, 140, 1.0), fg()),
                    Role::Assistant => (rgba(255, 255, 255, 0.045), fg()),
                    Role::Error => (rgba(170, 60, 60, 0.30), rgba(255, 200, 196, 1.0)),
                };
                fill_rrect(pm, bx, y, bw, bh, 12.0, fill);
                match &body {
                    Body::Plain(lines) => {
                        let mut ly = y + BPAD;
                        for l in lines {
                            if !l.is_empty() {
                                self.text.draw(pm, l, bx + BPAD, ly + 15.0, SIZE, Weight::Regular, tc);
                            }
                            ly += LH;
                        }
                    }
                    Body::Md(a) => {
                        let a = a.clone();
                        self.paint_answer(pm, &a, i, bx + BPAD, y + BPAD, bw - 2.0 * BPAD, (area.1, area.1 + area.3));
                    }
                }
                // Waiting for the first words of the answer.
                if streaming && bi + 1 == n && role == Role::Assistant && self.msgs[i].content.is_empty() {
                    for k in 0..3 {
                        fill_circle(pm, bx + BPAD + 5.0 + k as f32 * 12.0, y + bh / 2.0, 3.2, dim());
                    }
                }
                let r = (bx, y, bw, bh);
                self.msg_rects.push((r, i));
                // Copy button on the hovered answer. Its hit area exists on every
                // answer, so a click lands even before the hover repaint.
                let cr = (bx + bw - 30.0, y + bh - 28.0, 26.0, 24.0);
                if role == Role::Assistant && !(streaming && bi + 1 == n) {
                    self.hits.push((cr, Hit::Copy(i)));
                }
                if role == Role::Assistant && self.hover_msg == Some(i) && !(streaming && bi + 1 == n) {
                    fill_rrect(pm, cr.0, cr.1, cr.2, cr.3, 7.0, rgba(40, 44, 56, 1.0));
                    if self.hover == Some(Hit::Copy(i)) {
                        fill_rrect(pm, cr.0, cr.1, cr.2, cr.3, 7.0, rgba(255, 255, 255, 0.10));
                    }
                    icons::copy(pm, cr.0 + 13.0, cr.1 + 12.0, 18.0, fg());
                }
            }
            y += bh + gap;
        }
        if self.msgs.is_empty() {
            let cy = area.1 + area.3 / 2.0;
            if self.conf.ready() {
                let t = self.lang.t("empty");
                let tw = self.sw(t, 16.0, Weight::Regular);
                icons::chat(pm, w / 2.0, cy - 30.0, 34.0, dim());
                self.text.draw(pm, t, ((w - tw) / 2.0).round(), cy + 20.0, 16.0, Weight::Regular, dim());
            } else {
                let t = self.lang.t("configure");
                let tw = self.sw(t, 14.0, Weight::Medium);
                let r = ((w - tw) / 2.0 - 16.0, cy - 18.0, tw + 32.0, 36.0);
                fill_rrect(pm, r.0, r.1, r.2, r.3, 10.0, if self.hover == Some(Hit::Configure) { rgba(139, 186, 255, 1.0) } else { accent() });
                self.text.draw(pm, t, r.0 + 16.0, r.1 + 23.0, 14.0, Weight::Medium, rgba(12, 18, 34, 1.0));
                self.hits.push((r, Hit::Configure));
            }
        }

        // Header and input are drawn last, over any message that runs under them.
        let sub = if self.conf.model.trim().is_empty() { None } else { Some(self.conf.model.trim().to_string()) };
        self.paint_header(pm, self.lang.t("title"), sub, false);
        fill_rect(pm, 0.0, iy - 8.0, w, h - iy + 8.0, bg());

        let ir = (PAD, iy, iw, ih);
        let focused = self.kb_focus;
        fill_rrect(pm, ir.0, ir.1, ir.2, ir.3, 12.0, if focused { accent() } else { rgba(255, 255, 255, 0.14) });
        fill_rrect(pm, ir.0 + 1.0, ir.1 + 1.0, ir.2 - 2.0, ir.3 - 2.0, 11.0, rgba(30, 34, 45, 1.0));
        self.hits.push((ir, Hit::Input));
        if self.input.is_empty() {
            self.text.draw(pm, self.lang.t("placeholder"), ir.0 + 12.0, ir.1 + 9.0 + 15.0, SIZE, Weight::Regular, dim());
        }
        for (k, &(s, e)) in lines[first..first + vis].iter().enumerate() {
            let ly = ir.1 + 9.0 + k as f32 * LH;
            let t = self.input[s..e].trim_end_matches('\n').to_string();
            if !t.is_empty() {
                self.text.draw(pm, &t, ir.0 + 12.0, ly + 15.0, SIZE, Weight::Regular, fg());
            }
            if focused && first + k == cur_line {
                let before = self.input[s..self.cur.min(e).max(s)].trim_end_matches('\n').to_string();
                let cx = ir.0 + 12.0 + self.sw(&before, SIZE, Weight::Regular);
                fill_rect(pm, cx.round(), ly + 2.0, 1.6, LH - 3.0, accent());
            }
        }
        // Send, or stop while the answer streams in.
        let sr = (w - PAD - 36.0, h - PAD - 36.0, 36.0, 36.0);
        let hit = if streaming { Hit::Stop } else { Hit::Send };
        let on = streaming || !self.input.trim().is_empty();
        let c = if self.hover == Some(hit) && on { rgba(139, 186, 255, 1.0) } else if on { accent() } else { rgba(255, 255, 255, 0.12) };
        fill_circle(pm, sr.0 + 18.0, sr.1 + 18.0, 18.0, c);
        let ic = if on { rgba(12, 18, 34, 1.0) } else { dim() };
        if streaming {
            icons::stop(pm, sr.0 + 18.0, sr.1 + 18.0, 26.0, ic);
        } else {
            icons::send(pm, sr.0 + 18.0, sr.1 + 18.0, 24.0, ic);
        }
        self.hits.push((sr, hit));

        if let Some((t, until)) = &self.toast {
            if Instant::now() < *until {
                let t = t.clone();
                let tw = self.sw(&t, 13.0, Weight::Medium);
                let r = ((w - tw) / 2.0 - 14.0, iy - 44.0, tw + 28.0, 30.0);
                fill_rrect(pm, r.0, r.1, r.2, r.3, 15.0, rgba(52, 58, 74, 1.0));
                self.text.draw(pm, &t, r.0 + 14.0, r.1 + 20.0, 13.0, Weight::Medium, fg());
            }
        }
    }

    fn field_value(&self, i: usize) -> String {
        match i {
            0 => self.conf.base_url.clone(),
            1 => {
                let k = &self.conf.api_key;
                let n = k.chars().count();
                if n <= 4 {
                    "•".repeat(n)
                } else {
                    let tail: String = k.chars().skip(n - 4).collect();
                    format!("{}{tail}", "•".repeat((n - 4).min(24)))
                }
            }
            _ => self.conf.model.clone(),
        }
    }

    fn field_mut(&mut self, i: usize) -> &mut String {
        match i {
            0 => &mut self.conf.base_url,
            1 => &mut self.conf.api_key,
            _ => &mut self.conf.model,
        }
    }

    fn paint_settings(&mut self, pm: &mut Pixmap) {
        let (w, h) = (pm.width() as f32, pm.height() as f32);
        let fields_y = HEADER + 14.0;
        let label_y = fields_y + 3.0 * 64.0 + 4.0;
        let top = label_y + 30.0;

        // Models of the service, filtered by what the model field holds. Drawn first:
        // they scroll under the fields, which are painted over them.
        let filter = self.conf.model.trim().to_lowercase();
        let mut list: Vec<(usize, String)> = self
            .models
            .iter()
            .enumerate()
            .filter(|(_, m)| filter.is_empty() || m.to_lowercase().contains(&filter))
            .map(|(i, m)| (i, m.clone()))
            .collect();
        if list.is_empty() {
            list = self.models.iter().cloned().enumerate().collect();
        }
        let mut x = PAD;
        let mut cy = top - self.models_scroll;
        let mut bottom = cy;
        for (i, m) in list {
            let label = self.text.fit(&m, 13.0, Weight::Regular, w - 2.0 * PAD - 24.0);
            let cw = self.sw(&label, 13.0, Weight::Regular) + 22.0;
            if x + cw > w - PAD && x > PAD {
                x = PAD;
                cy += 32.0;
            }
            let r = (x, cy, cw, 26.0);
            if cy + 26.0 > top && cy < h {
                let sel = m == self.conf.model.trim();
                let hov = self.hover == Some(Hit::Model(i));
                let c = if sel { accent() } else if hov { rgba(255, 255, 255, 0.16) } else { rgba(255, 255, 255, 0.07) };
                fill_rrect(pm, r.0, r.1, r.2, r.3, 13.0, c);
                self.text.draw(pm, &label, r.0 + 11.0, r.1 + 18.0, 13.0, Weight::Regular, if sel { rgba(12, 18, 34, 1.0) } else { fg() });
                self.hits.push((r, Hit::Model(i)));
            }
            x += cw + 6.0;
            bottom = cy + 26.0;
        }
        self.max_scroll = (bottom + self.models_scroll - h + PAD).max(0.0);
        fill_rect(pm, 0.0, 0.0, w, top - 2.0, bg());
        if let Some(note) = self.models_note.clone() {
            let lines = self.wrap(&note, 13.0, Weight::Regular, w - 2.0 * PAD - 4.0);
            for (k, &(s0, e0)) in lines.iter().take(4).enumerate() {
                let t = note[s0..e0].trim_end_matches('\n').to_string();
                self.text.draw(pm, &t, PAD + 2.0, top + 14.0 + k as f32 * 18.0, 13.0, Weight::Regular, dim());
            }
        }

        let mut y = fields_y;
        let labels = [self.lang.t("base"), self.lang.t("key"), self.lang.t("model")];
        for (i, label) in labels.iter().enumerate() {
            self.text.draw(pm, label, PAD + 2.0, y + 12.0, 12.0, Weight::Medium, dim());
            let r = (PAD, y + 18.0, w - 2.0 * PAD, 34.0);
            let focused = self.field == i && self.kb_focus;
            fill_rrect(pm, r.0, r.1, r.2, r.3, 10.0, if focused { accent() } else { rgba(255, 255, 255, 0.14) });
            fill_rrect(pm, r.0 + 1.0, r.1 + 1.0, r.2 - 2.0, r.3 - 2.0, 9.0, rgba(30, 34, 45, 1.0));
            // Show the end of a long value: that is where typing happens.
            let v = self.field_value(i);
            let maxw = r.2 - 24.0;
            let mut shown: Vec<char> = Vec::new();
            let mut acc = 0.0;
            for c in v.chars().rev() {
                let cw = self.cw(c, SIZE, Weight::Regular);
                if acc + cw > maxw {
                    break;
                }
                acc += cw;
                shown.push(c);
            }
            let shown: String = shown.into_iter().rev().collect();
            let end = self.text.draw(pm, &shown, r.0 + 12.0, r.1 + 23.0, SIZE, Weight::Regular, fg());
            if focused {
                fill_rect(pm, end.round() + 1.0, r.1 + 8.0, 1.6, 18.0, accent());
            }
            self.hits.push((r, Hit::Field(i)));
            y += 64.0;
        }
        self.text.draw(pm, self.lang.t("models"), PAD + 2.0, label_y + 14.0, 12.0, Weight::Medium, dim());
        let rr = (w - PAD - 28.0, label_y - 2.0, 28.0, 26.0);
        self.icon_button(pm, rr, Hit::Reload);
        icons::reload(pm, rr.0 + 14.0, rr.1 + 13.0, 18.0, fg());
        self.paint_header(pm, self.lang.t("settings"), None, true);
    }

    fn render(&mut self) {
        let Some(s) = self.surf.as_ref() else { return };
        if !s.configured || s.w == 0 || s.h == 0 || !self.dirty {
            return;
        }
        let (w, h) = (s.w, s.h);
        let idx = match s.bufs.iter().position(|b| !b.busy && b.w == w && b.h == h) {
            Some(i) => i,
            None if s.bufs.len() < 2 => {
                let b = new_buf(&self.shm, &self.qh, s.gen, s.bufs.len(), w, h);
                self.surf.as_mut().unwrap().bufs.push(b);
                self.surf.as_ref().unwrap().bufs.len() - 1
            }
            None => return, // both buffers are with the compositor; draw on release
        };
        let mut pm = match self.pixmap.take() {
            Some(p) if p.width() == w && p.height() == h => p,
            _ => Pixmap::new(w, h).expect("pixmap"),
        };
        self.paint(&mut pm);
        let s = self.surf.as_mut().unwrap();
        let b = &mut s.bufs[idx];
        draw::copy_to_shm(&pm, &mut b.map);
        b.busy = true;
        s.wl.attach(Some(&b.wl), 0, 0);
        s.wl.damage_buffer(0, 0, w as i32, h as i32);
        s.wl.commit();
        self.pixmap = Some(pm);
        self.dirty = false;
        self.last_render = Instant::now();
    }

    // ----- actions -----

    fn send(&mut self) {
        if self.job.is_some() {
            return;
        }
        let text = self.input.trim().to_string();
        if text.is_empty() {
            return;
        }
        if !self.conf.ready() {
            self.open_settings();
            return;
        }
        self.msgs.push(Msg { role: Role::User, content: text });
        let body = api::chat_body(&self.conf, &self.msgs);
        self.msgs.push(Msg { role: Role::Assistant, content: String::new() });
        self.input.clear();
        self.cur = 0;
        self.scroll = 0.0;
        match api::Job::start(&self.conf, api::Kind::Chat, Some(body)) {
            Ok(j) => self.job = Some(j),
            Err(e) => self.fail(if e.contains("No such file") { self.lang.t("no_curl").into() } else { e }),
        }
        self.mark();
    }

    fn stop(&mut self) {
        if let Some(j) = self.job.take() {
            j.cancel();
        }
        if self.msgs.last().is_some_and(|m| m.role == Role::Assistant && m.content.is_empty()) {
            self.msgs.pop();
        }
        conf::save_history(&self.msgs);
        self.mark();
    }

    /// Shows an error in place of the answer that did not come.
    fn fail(&mut self, e: String) {
        match self.msgs.last_mut() {
            Some(m) if m.role == Role::Assistant && m.content.is_empty() => {
                m.role = Role::Error;
                m.content = e;
            }
            _ => self.msgs.push(Msg { role: Role::Error, content: e }),
        }
    }

    fn new_chat(&mut self) {
        if let Some(j) = self.job.take() {
            j.cancel();
        }
        self.msgs.clear();
        self.md_cache.clear();
        self.scroll = 0.0;
        conf::save_history(&self.msgs);
        self.mark();
    }

    fn open_settings(&mut self) {
        self.view = View::Settings;
        self.field = if self.conf.api_key.is_empty() && !self.conf.base_url.is_empty() { 1 } else { 0 };
        self.models_scroll = 0.0;
        if self.models.is_empty() {
            self.fetch_models();
        }
        self.mark();
    }

    fn close_settings(&mut self) {
        self.view = View::Chat;
        self.save_conf();
        self.mark();
    }

    fn fetch_models(&mut self) {
        if let Some(j) = self.mjob.take() {
            j.cancel();
        }
        if self.conf.base().is_empty() {
            return;
        }
        match api::Job::start(&self.conf, api::Kind::Models, None) {
            Ok(j) => {
                self.mjob = Some(j);
                self.models_note = Some(self.lang.t("loading").into());
            }
            Err(e) => self.models_note = Some(e),
        }
        self.mark();
    }

    fn job_events(&mut self, models: bool) {
        let evs = match if models { self.mjob.as_mut() } else { self.job.as_mut() } {
            Some(j) => j.read(),
            None => return,
        };
        for ev in evs {
            match ev {
                api::Ev::Delta(s) => {
                    if let Some(m) = self.msgs.last_mut().filter(|m| m.role == Role::Assistant) {
                        m.content.push_str(&s);
                    }
                }
                api::Ev::Models(list) => {
                    self.models_note = if list.is_empty() { Some(self.lang.t("no_models").into()) } else { None };
                    self.models = list;
                }
                api::Ev::Done(r) => {
                    if models {
                        self.mjob = None;
                        if let Err(e) = r {
                            self.models_note = Some(e);
                        }
                    } else {
                        self.job = None;
                        match r {
                            Ok(()) if self.msgs.last().is_some_and(|m| m.role == Role::Assistant && m.content.is_empty()) => {
                                self.fail(self.lang.t("empty_answer").into())
                            }
                            Ok(()) => {}
                            Err(e) => self.fail(e),
                        }
                        conf::save_history(&self.msgs);
                    }
                }
            }
        }
        self.mark();
    }

    // ----- clipboard -----

    fn copy(&mut self, text: String) {
        let (Some(mgr), Some(dev)) = (&self.data_mgr, &self.data_dev) else { return };
        if let Some((old, _)) = self.source.take() {
            old.destroy();
        }
        let src = mgr.create_data_source(&self.qh, ());
        for m in ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING", "TEXT", "STRING"] {
            src.offer(m.into());
        }
        dev.set_selection(Some(&src), self.serial);
        self.source = Some((src, text));
        self.toast = Some((self.lang.t("copied").into(), Instant::now() + Duration::from_millis(1400)));
        self.mark();
    }

    fn request_paste(&mut self) {
        if let Some((_, own)) = &self.source {
            let t = own.clone();
            self.insert(&t);
            return;
        }
        let Some(offer) = &self.selection else { return };
        let mimes = self.offers.iter().find(|(o, _)| o == offer).map(|(_, m)| m.clone()).unwrap_or_default();
        let Some(mime) = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "TEXT", "STRING"]
            .iter()
            .find(|m| mimes.iter().any(|x| x == *m))
        else {
            return;
        };
        let Ok((r, wfd)) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC) else { return };
        offer.receive(mime.to_string(), wfd.as_fd());
        drop(wfd);
        rustix::io::ioctl_fionbio(&r, true).ok();
        self.paste = Some((r, Vec::new()));
    }

    fn paste_ready(&mut self) {
        let Some((fd, buf)) = self.paste.as_mut() else { return };
        let mut chunk = [0u8; 4096];
        let mut done = false;
        loop {
            match rustix::io::read(&*fd, &mut chunk) {
                Ok(0) => {
                    done = true;
                    break;
                }
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(rustix::io::Errno::AGAIN) => break,
                Err(rustix::io::Errno::INTR) => continue,
                Err(_) => {
                    done = true;
                    break;
                }
            }
            if buf.len() > 1 << 20 {
                done = true;
                break;
            }
        }
        if done {
            let (_, buf) = self.paste.take().unwrap();
            let t = String::from_utf8_lossy(&buf).replace("\r\n", "\n");
            self.insert(&t);
        }
    }

    // ----- keyboard -----

    fn insert(&mut self, s: &str) {
        match self.view {
            View::Chat => {
                self.input.insert_str(self.cur, s);
                self.cur += s.len();
            }
            View::Settings => {
                // Single-line fields: a pasted key or address loses its newlines.
                let clean: String = s.chars().filter(|c| !c.is_control()).collect();
                let f = self.field;
                self.field_mut(f).push_str(clean.trim());
                self.conf_dirty = true;
            }
        }
        self.mark();
    }

    /// Handles a key press. Returns whether holding the key should repeat it.
    fn key(&mut self, raw: u32) -> bool {
        let ctrl = self.mods & MOD_CTRL != 0;
        let mut shift = self.mods & MOD_SHIFT != 0;
        // Keys are read through the keymap (keysyms), never by physical code: virtual
        // keyboards and other layouts number their keys differently.
        let mut letter = None; // the key's plain ASCII keysym, for Ctrl shortcuts
        let (code, ch) = match self.lookup.as_ref() {
            Some(t) => {
                let syms: Vec<(u32, Option<char>)> = t
                    .lookup(GroupIndex(self.group), ModifierMask(self.mods), Keycode::from_evdev(raw))
                    .into_iter()
                    .map(|k| (k.keysym().0, k.char()))
                    .collect();
                let code = syms.iter().find_map(|&(sym, _)| match sym {
                    0xff1b => Some(1),           // Escape
                    0xff0d | 0xff8d => Some(28), // Return, KP_Enter
                    0xff08 => Some(14),          // BackSpace
                    0xffff => Some(111),         // Delete
                    0xff51 => Some(105),         // Left
                    0xff53 => Some(106),         // Right
                    0xff52 => Some(103),         // Up
                    0xff54 => Some(108),         // Down
                    0xff50 => Some(102),         // Home
                    0xff57 => Some(107),         // End
                    0xff55 => Some(104),         // Page_Up
                    0xff56 => Some(109),         // Page_Down
                    0xff09 => Some(15),          // Tab
                    0xfe20 => {
                        shift = true;
                        Some(15) // ISO_Left_Tab
                    }
                    _ => None,
                });
                letter = syms.iter().find_map(|&(sym, _)| (0x20..0x7f).contains(&sym).then(|| char::from(sym as u8)));
                (code.unwrap_or(0), syms.iter().find_map(|&(_, c)| c))
            }
            None => (raw, None),
        };
        let repeats = if code != 0 { !matches!(code, 1 | 28 | 15) } else { ch.is_some_and(|c| !c.is_control()) };
        if ctrl {
            match letter.or(ch).map(|c| c.to_ascii_lowercase()) {
                Some('v') => self.request_paste(),
                Some('n') if self.view == View::Chat => self.new_chat(),
                Some('u') if self.view == View::Chat => {
                    self.input.clear();
                    self.cur = 0;
                    self.mark();
                }
                _ => {}
            }
            return false;
        }
        match self.view {
            View::Chat => self.chat_key(code, shift, ch),
            View::Settings => self.settings_key(code, shift, ch),
        }
        repeats
    }

    fn chat_key(&mut self, code: u32, shift: bool, ch: Option<char>) {
        let prev = |s: &str, i: usize| s[..i].chars().next_back().map(|c| i - c.len_utf8()).unwrap_or(0);
        let next = |s: &str, i: usize| s[i..].chars().next().map(|c| i + c.len_utf8()).unwrap_or(i);
        match code {
            1 => return self.hide(),                                     // Esc
            28 | 96 if shift => self.insert("\n"),                       // Shift+Enter
            28 | 96 => return self.send(),                               // Enter
            14 if self.cur > 0 => {                                      // Backspace
                let p = prev(&self.input, self.cur);
                self.input.replace_range(p..self.cur, "");
                self.cur = p;
            }
            111 if self.cur < self.input.len() => {                      // Delete
                let n = next(&self.input, self.cur);
                self.input.replace_range(self.cur..n, "");
            }
            105 => self.cur = prev(&self.input, self.cur),               // Left
            106 => self.cur = next(&self.input, self.cur),               // Right
            102 => self.cur = self.input[..self.cur].rfind('\n').map(|i| i + 1).unwrap_or(0), // Home
            107 => self.cur = self.input[self.cur..].find('\n').map(|i| self.cur + i).unwrap_or(self.input.len()), // End
            104 => self.scroll = (self.scroll + 300.0).min(self.max_scroll), // PageUp
            109 => self.scroll = (self.scroll - 300.0).max(0.0),          // PageDown
            _ => match ch {
                Some(c) if !c.is_control() => {
                    let mut b = [0u8; 4];
                    let s = c.encode_utf8(&mut b).to_string();
                    return self.insert(&s);
                }
                _ => return,
            },
        }
        self.mark();
    }

    fn settings_key(&mut self, code: u32, shift: bool, ch: Option<char>) {
        match code {
            1 => return self.close_settings(),                                  // Esc
            15 if shift => self.field = (self.field + 2) % 3,                   // Shift+Tab
            15 | 108 => self.field = (self.field + 1) % 3,                      // Tab, Down
            103 => self.field = (self.field + 2) % 3,                           // Up
            28 | 96 => {                                                        // Enter
                self.save_conf();
                if self.field < 2 {
                    self.fetch_models();
                    self.field += 1;
                } else {
                    return self.close_settings();
                }
            }
            14 => {
                let f = self.field;
                if self.field_mut(f).pop().is_some() {
                    self.conf_dirty = true;
                }
            }
            _ => match ch {
                Some(c) if !c.is_control() => {
                    let f = self.field;
                    self.field_mut(f).push(c);
                    self.conf_dirty = true;
                }
                _ => return,
            },
        }
        self.mark();
    }

    // ----- pointer -----

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }

    fn pointer_moved(&mut self) {
        let h = self.hit_at(self.px, self.py);
        let m = self.msg_rects.iter().find(|(r, _)| inside(*r, self.px, self.py)).map(|(_, i)| *i);
        if h != self.hover || m != self.hover_msg {
            self.hover = h;
            self.hover_msg = m;
            self.mark();
        }
    }

    fn click(&mut self, button: u32) {
        if button == BTN_RIGHT {
            // Right click copies a whole message.
            if let Some(&(_, i)) = self.msg_rects.iter().find(|(r, _)| inside(*r, self.px, self.py)) {
                let t = self.msgs[i].content.clone();
                self.copy(t);
            }
            return;
        }
        if button != BTN_LEFT {
            return;
        }
        match self.hit_at(self.px, self.py) {
            Some(Hit::New) => self.new_chat(),
            Some(Hit::OpenSettings) | Some(Hit::Configure) => self.open_settings(),
            Some(Hit::Back) => self.close_settings(),
            Some(Hit::Detach) => self.detach_toggle(),
            Some(Hit::Close) => self.hide(),
            Some(Hit::Send) => self.send(),
            Some(Hit::Stop) => self.stop(),
            Some(Hit::Input) => self.mark(),
            Some(Hit::Field(i)) => {
                if self.field != i {
                    self.save_conf();
                    if self.field < 2 {
                        self.fetch_models(); // the address or the key may have changed
                    }
                }
                self.field = i;
                self.mark();
            }
            Some(Hit::Model(i)) => {
                if let Some(m) = self.models.get(i) {
                    self.conf.model = m.clone();
                    self.conf_dirty = true;
                    self.save_conf();
                    self.close_settings();
                }
            }
            Some(Hit::Reload) => {
                self.save_conf();
                self.fetch_models();
            }
            Some(Hit::Copy(i)) => {
                let t = self.msgs[i].content.clone();
                self.copy(t);
            }
            Some(Hit::Link(i, li)) => {
                let url = self.md_cache.get(&i).and_then(|(_, a)| a.links.get(li as usize).cloned());
                if let Some(url) = url {
                    self.open_link(url);
                }
            }
            None => {}
        }
    }

    /// Opens a link with xdg-open, or copies it when nothing can open it.
    fn open_link(&mut self, url: String) {
        // xdg-open exists even with no browser: ask for the scheme's handler first.
        let scheme = url.split(':').next().unwrap_or("").to_ascii_lowercase();
        let handler = ["http", "https", "mailto"].contains(&scheme.as_str())
            && std::process::Command::new("xdg-mime")
                .args(["query", "default", &format!("x-scheme-handler/{scheme}")])
                .stderr(std::process::Stdio::null())
                .output()
                .is_ok_and(|o| o.status.success() && !String::from_utf8_lossy(&o.stdout).trim().is_empty());
        if handler {
            let _ = std::process::Command::new("setsid")
                .arg("xdg-open")
                .arg(&url)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
        } else {
            self.copy(url);
            self.toast = Some((self.lang.t("link_copied").into(), Instant::now() + Duration::from_millis(1600)));
        }
    }

    fn wheel(&mut self, v: f32) {
        match self.view {
            View::Chat => self.scroll = (self.scroll - v * 2.0).clamp(0.0, self.max_scroll),
            View::Settings => self.models_scroll = (self.models_scroll + v * 2.0).clamp(0.0, self.max_scroll),
        }
        self.mark();
    }
}

fn new_buf(shm: &WlShm, qh: &QueueHandle<State>, gen: u32, idx: usize, w: u32, h: u32) -> Buf {
    let stride = w * 4;
    let size = (stride * h) as u64;
    let fd = rustix::fs::memfd_create("aura-chat", rustix::fs::MemfdFlags::CLOEXEC).expect("memfd_create");
    let file = std::fs::File::from(fd);
    file.set_len(size).expect("set_len");
    let map = unsafe { MmapMut::map_mut(&file) }.expect("mmap");
    let pool = shm.create_pool(file.as_fd(), size as i32, qh, ());
    let wl = pool.create_buffer(0, w as i32, h as i32, stride as i32, wl_shm::Format::Argb8888, qh, (gen, idx));
    pool.destroy();
    Buf { wl, map, w, h, busy: false }
}

// ---------- Wayland events ----------

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &WlRegistry, _: <WlRegistry as Proxy>::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

delegate_noop!(State: WlCompositor);
delegate_noop!(State: WlShmPool);
delegate_noop!(State: ZwlrLayerShellV1);
delegate_noop!(State: WpCursorShapeManagerV1);
delegate_noop!(State: WpCursorShapeDeviceV1);
delegate_noop!(State: WlDataDeviceManager);
delegate_noop!(State: ignore WlShm);
delegate_noop!(State: ignore WlSurface);

impl Dispatch<WlBuffer, (u32, usize)> for State {
    fn event(state: &mut Self, _: &WlBuffer, event: wl_buffer::Event, data: &(u32, usize), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_buffer::Event::Release = event {
            if let Some(s) = state.surf.as_mut().filter(|s| s.gen == data.0) {
                if let Some(b) = s.bufs.get_mut(data.1) {
                    b.busy = false;
                }
            }
        }
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, ()> for State {
    fn event(state: &mut Self, ls: &ZwlrLayerSurfaceV1, event: zwlr_layer_surface_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            zwlr_layer_surface_v1::Event::Configure { serial, width, height } => {
                ls.ack_configure(serial);
                if let Some(s) = state.surf.as_mut() {
                    if !matches!(&s.shell, Shell::Layer(l) if l == ls) {
                        return;
                    }
                    if s.w != width || s.h != height {
                        for b in s.bufs.drain(..) {
                            b.wl.destroy();
                        }
                    }
                    s.w = width;
                    s.h = height;
                    s.configured = true;
                }
                state.mark();
            }
            zwlr_layer_surface_v1::Event::Closed => state.hide(),
            _ => {}
        }
    }
}

impl Dispatch<XdgWmBase, ()> for State {
    fn event(_: &mut Self, wm: &XdgWmBase, event: xdg_wm_base::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm.pong(serial);
        }
    }
}

impl Dispatch<XdgSurface, ()> for State {
    fn event(state: &mut Self, xs: &XdgSurface, event: xdg_surface::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_surface::Event::Configure { serial } = event {
            xs.ack_configure(serial);
            if let Some(s) = state.surf.as_mut() {
                if !matches!(&s.shell, Shell::Xdg(x, _) if x == xs) {
                    return;
                }
                let (w, h) = (
                    if s.pending.0 == 0 { WIN_W } else { s.pending.0 },
                    if s.pending.1 == 0 { WIN_H } else { s.pending.1 },
                );
                if s.w != w || s.h != h {
                    for b in s.bufs.drain(..) {
                        b.wl.destroy();
                    }
                }
                s.w = w;
                s.h = h;
                s.configured = true;
            }
            state.mark();
        }
    }
}

impl Dispatch<XdgToplevel, ()> for State {
    fn event(state: &mut Self, top: &XdgToplevel, event: xdg_toplevel::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            xdg_toplevel::Event::Configure { width, height, .. } => {
                if let Some(s) = state.surf.as_mut() {
                    if matches!(&s.shell, Shell::Xdg(_, t) if t == top) {
                        s.pending = (width.max(0) as u32, height.max(0) as u32);
                    }
                }
            }
            xdg_toplevel::Event::Close => state.hide(),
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
        match event {
            wl_pointer::Event::Enter { serial, surface_x, surface_y, .. } => {
                state.px = surface_x as f32;
                state.py = surface_y as f32;
                if let Some(d) = &state.cursor_dev {
                    d.set_shape(serial, wp_cursor_shape_device_v1::Shape::Default);
                }
                state.pointer_moved();
            }
            wl_pointer::Event::Leave { .. } => {
                state.hover = None;
                state.hover_msg = None;
                state.mark();
            }
            wl_pointer::Event::Motion { surface_x, surface_y, .. } => {
                state.px = surface_x as f32;
                state.py = surface_y as f32;
                state.pointer_moved();
            }
            wl_pointer::Event::Button { serial, button, state: WEnum::Value(wl_pointer::ButtonState::Pressed), .. } => {
                state.serial = serial;
                state.click(button);
                state.pointer_moved();
            }
            wl_pointer::Event::Axis { axis: WEnum::Value(wl_pointer::Axis::VerticalScroll), value, .. } => {
                state.wheel(value as f32);
            }
            _ => {}
        }
    }
}

impl Dispatch<WlKeyboard, ()> for State {
    fn event(state: &mut Self, _: &WlKeyboard, event: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_keyboard::Event::Keymap { format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1), fd, size } => {
                let file = std::fs::File::from(fd);
                let Ok(map) = (unsafe { memmap2::MmapOptions::new().len(size as usize).map_copy_read_only(&file) }) else { return };
                let bytes = &map[..];
                let bytes = bytes.strip_suffix(&[0]).unwrap_or(bytes);
                let ctx = kbvm::xkb::Context::default();
                let mut diags: Vec<kbvm::xkb::diagnostic::Diagnostic> = Vec::new();
                if let Ok(km) = ctx.keymap_from_bytes(&mut diags, None, bytes) {
                    state.lookup = Some(km.to_builder().build_lookup_table());
                }
            }
            wl_keyboard::Event::Enter { serial, .. } => {
                state.serial = serial;
                state.kb_focus = true;
                state.mark();
            }
            wl_keyboard::Event::Leave { .. } => {
                state.kb_focus = false;
                state.held = None;
                state.mark();
            }
            wl_keyboard::Event::Modifiers { mods_depressed, mods_latched, mods_locked, group, .. } => {
                state.mods = mods_depressed | mods_latched | mods_locked;
                state.group = group;
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => state.repeat = (rate, delay),
            wl_keyboard::Event::Key { serial, key, state: WEnum::Value(ks), .. } => match ks {
                wl_keyboard::KeyState::Pressed => {
                    state.serial = serial;
                    let repeats = state.key(key);
                    state.held = if repeats && state.repeat.0 > 0 {
                        Some((key, Instant::now() + Duration::from_millis(state.repeat.1.max(0) as u64)))
                    } else {
                        None
                    };
                }
                _ => {
                    if state.held.is_some_and(|(k, _)| k == key) {
                        state.held = None;
                    }
                }
            },
            _ => {}
        }
    }
}

impl Dispatch<WlDataDevice, ()> for State {
    fn event(state: &mut Self, _: &WlDataDevice, event: wl_data_device::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_data_device::Event::DataOffer { id } => state.offers.push((id, Vec::new())),
            wl_data_device::Event::Selection { id } => {
                // Offers other than the new selection are of no further use.
                let keep = id.clone();
                state.offers.retain(|(o, _)| {
                    if Some(o) == keep.as_ref() {
                        true
                    } else {
                        o.destroy();
                        false
                    }
                });
                state.selection = id;
            }
            _ => {}
        }
    }

    event_created_child!(State, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, ()),
    ]);
}

impl Dispatch<WlDataOffer, ()> for State {
    fn event(state: &mut Self, offer: &WlDataOffer, event: wl_data_offer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_data_offer::Event::Offer { mime_type } = event {
            if let Some((_, m)) = state.offers.iter_mut().find(|(o, _)| o == offer) {
                m.push(mime_type);
            }
        }
    }
}

impl Dispatch<WlDataSource, ()> for State {
    fn event(state: &mut Self, src: &WlDataSource, event: wl_data_source::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_data_source::Event::Send { fd, .. } => {
                if let Some((_, text)) = state.source.as_ref().filter(|(s, _)| s == src) {
                    let mut f = std::fs::File::from(fd);
                    let _ = f.write_all(text.as_bytes());
                }
            }
            wl_data_source::Event::Cancelled => {
                if state.source.as_ref().is_some_and(|(s, _)| s == src) {
                    state.source = None;
                }
                src.destroy();
            }
            _ => {}
        }
    }
}

// ---------- main ----------

fn socket_path() -> PathBuf {
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    PathBuf::from(dir).join("aura-chat.sock")
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut start_shown = false;
    if let Some(cmd) = args.get(1) {
        if !["toggle", "show", "hide"].contains(&cmd.as_str()) {
            eprintln!("usage: aura-chat [toggle|show|hide]");
            std::process::exit(2);
        }
        let s = UnixDatagram::unbound().expect("socket");
        if s.send_to(cmd.as_bytes(), socket_path()).is_ok() {
            return;
        }
        if cmd == "hide" {
            return;
        }
        start_shown = true; // nobody listening: become the chat, shown
    }

    let conn = Connection::connect_to_env().expect("no Wayland compositor (WAYLAND_DISPLAY)");
    let (globals, mut queue) = registry_queue_init::<State>(&conn).expect("registry");
    let qh = queue.handle();
    let compositor: WlCompositor = globals.bind(&qh, 4..=6, ()).expect("wl_compositor");
    let shm: WlShm = globals.bind(&qh, 1..=1, ()).expect("wl_shm");
    let layer_shell: Option<ZwlrLayerShellV1> = globals.bind(&qh, 1..=4, ()).ok();
    let wm_base: Option<XdgWmBase> = globals.bind(&qh, 1..=5, ()).ok();
    let cursor_mgr: Option<WpCursorShapeManagerV1> = globals.bind(&qh, 1..=1, ()).ok();
    let seat: WlSeat = globals.bind(&qh, 1..=7, ()).expect("wl_seat");
    let data_mgr: Option<WlDataDeviceManager> = globals.bind(&qh, 1..=3, ()).ok();
    let data_dev = data_mgr.as_ref().map(|m| m.get_data_device(&seat, &qh, ()));

    let conf = Conf::load();
    let mut state = State {
        qh: qh.clone(),
        compositor,
        shm,
        layer_shell,
        wm_base,
        cursor_mgr,
        cursor_dev: None,
        pointer: None,
        keyboard: None,
        data_mgr,
        data_dev,
        offers: Vec::new(),
        selection: None,
        source: None,
        paste: None,
        surf: None,
        gen: 0,
        place: Place::Hidden,
        view: View::Chat,
        dirty: true,
        last_render: Instant::now(),
        pixmap: None,
        text: Text::rich(),
        widths: HashMap::new(),
        md_cache: HashMap::new(),
        lang: Lang::from_env(),
        conf,
        conf_dirty: false,
        msgs: conf::load_history(),
        input: String::new(),
        cur: 0,
        scroll: 0.0,
        max_scroll: 0.0,
        field: 0,
        models: Vec::new(),
        models_note: None,
        models_scroll: 0.0,
        job: None,
        mjob: None,
        toast: None,
        hits: Vec::new(),
        hover: None,
        msg_rects: Vec::new(),
        hover_msg: None,
        px: 0.0,
        py: 0.0,
        serial: 0,
        lookup: None,
        mods: 0,
        group: 0,
        kb_focus: false,
        repeat: (25, 600),
        held: None,
    };

    let path = socket_path();
    let _ = std::fs::remove_file(&path);
    let sock = UnixDatagram::bind(&path).expect("control socket");
    sock.set_nonblocking(true).ok();
    if start_shown {
        state.show();
    }

    loop {
        // While an answer streams in, draw at most every FRAME.
        let streaming = state.job.is_some();
        let frame_wait = if state.dirty && streaming {
            FRAME.saturating_sub(state.last_render.elapsed())
        } else {
            Duration::ZERO
        };
        if frame_wait.is_zero() {
            state.render();
        }
        queue.flush().ok();
        let Some(guard) = queue.prepare_read() else {
            if let Err(e) = queue.dispatch_pending(&mut state) {
            eprintln!("aura-chat: dispatch: {e} {:?}", conn.protocol_error());
            break;
        }
            continue;
        };
        let mut timeout: i32 = -1;
        let mut at = |d: Duration| {
            let ms = d.as_millis().min(i32::MAX as u128) as i32 + 1;
            timeout = if timeout < 0 { ms } else { timeout.min(ms) };
        };
        if state.dirty && !frame_wait.is_zero() {
            at(frame_wait);
        }
        if let Some((_, t)) = state.held {
            at(t.saturating_duration_since(Instant::now()));
        }
        if let Some((_, t)) = &state.toast {
            at(t.saturating_duration_since(Instant::now()));
        }
        let ready = {
            let fd = guard.connection_fd();
            let mut fds = vec![PollFd::new(&fd, PollFlags::IN), PollFd::new(&sock, PollFlags::IN)];
            let mut slots = [None::<usize>; 3];
            if let Some(j) = &state.job {
                slots[0] = Some(fds.len());
                fds.push(PollFd::new(&j.out, PollFlags::IN));
            }
            if let Some(j) = &state.mjob {
                slots[1] = Some(fds.len());
                fds.push(PollFd::new(&j.out, PollFlags::IN));
            }
            if let Some((p, _)) = &state.paste {
                slots[2] = Some(fds.len());
                fds.push(PollFd::new(p, PollFlags::IN));
            }
            let _ = poll(&mut fds, timeout);
            let on = |i: Option<usize>| i.is_some_and(|i| !fds[i].revents().is_empty());
            (!fds[0].revents().is_empty(), fds[1].revents().contains(PollFlags::IN), on(slots[0]), on(slots[1]), on(slots[2]))
        };
        let (wl_ready, sock_ready, job_ready, mjob_ready, paste_ready) = ready;
        if wl_ready {
            if let Err(e) = guard.read() {
                // Nothing to read after all (the poll woke up early): not an error.
                if matches!(&e, wayland_client::backend::WaylandError::Io(io) if io.kind() == std::io::ErrorKind::WouldBlock) {
                    continue;
                }
                eprintln!("aura-chat: lost the compositor: {e} {:?}", conn.protocol_error());
                break;
            }
        } else {
            drop(guard);
        }
        if let Err(e) = queue.dispatch_pending(&mut state) {
            eprintln!("aura-chat: dispatch: {e} {:?}", conn.protocol_error());
            break;
        }
        if sock_ready {
            let mut buf = [0u8; 32];
            while let Ok(n) = sock.recv(&mut buf) {
                match &buf[..n] {
                    b"toggle" => state.toggle(),
                    b"show" => state.show(),
                    b"hide" => state.hide(),
                    _ => {}
                }
            }
        }
        if job_ready {
            state.job_events(false);
        }
        if mjob_ready {
            state.job_events(true);
        }
        if paste_ready {
            state.paste_ready();
        }
        if let Some((key, t)) = state.held {
            if Instant::now() >= t {
                let every = Duration::from_millis((1000 / state.repeat.0.max(1)) as u64);
                state.held = Some((key, Instant::now() + every));
                state.key(key);
            }
        }
        if state.toast.as_ref().is_some_and(|(_, t)| Instant::now() >= *t) {
            state.toast = None;
            state.mark();
        }
    }
    if let Some(j) = state.job.take() {
        j.cancel();
    }
    let _ = std::fs::remove_file(&path);
}
