//! A mail as its sender laid it out.
//!
//! litehtml reads the HTML and CSS and places everything; lite-ui measures and
//! draws. A page is laid out for a width into a list of things to draw, in
//! order; painting replays the ones that show. Nothing is fetched here: the
//! app gives the pictures it has, by address.

mod tidy;

use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};

use lite_ui::canvas::{clipped, fill_rect, rrect_path};
use lite_ui::image::blend_scaled;
use lite_ui::tiny_skia::{Color, FillRule, GradientStop, LinearGradient, Paint, Pixmap, Point, RadialGradient, SpreadMode, Transform};
use lite_ui::{Canvas, Text, Weight, R};

#[repr(C)]
struct RawCmd {
    kind: i32,
    font: i32,
    color: u32,
    color2: u32,
    text: *const c_char,
    rect: [f32; 4],
    clip: [f32; 4],
    radius: [f32; 4],
    widths: [f32; 4],
    colors: [u32; 4],
    flags: i32,
}

#[repr(C)]
struct RawHost {
    me: *mut c_void,
    font: extern "C" fn(*mut c_void, *const c_char, f32, i32, i32, i32, *mut f32) -> i32,
    width: extern "C" fn(*mut c_void, *const c_char, i32) -> f32,
    picture: extern "C" fn(*mut c_void, *const c_char, *mut f32, *mut f32) -> i32,
    draw: extern "C" fn(*mut c_void, *const RawCmd),
}

#[repr(C)]
struct RawPage {
    _private: [u8; 0],
}

extern "C" {
    fn lm_open(html: *const c_char, sheet: *const c_char, host: *const RawHost, view: f32) -> *mut RawPage;
    fn lm_layout(page: *mut RawPage, view: f32, w: *mut f32, h: *mut f32) -> i32;
    fn lm_draw(page: *mut RawPage) -> i32;
    fn lm_link(page: *mut RawPage, x: f32, y: f32) -> *const c_char;
    fn lm_close(page: *mut RawPage);
}

#[derive(Clone, Copy, PartialEq)]
struct Font {
    face: Weight,
    size: f32,
    /// The bits of `text-decoration-line`: under, over, through.
    line: i32,
}

impl Font {
    fn ascent(&self) -> f32 {
        (self.size * 0.927).round()
    }
    fn descent(&self) -> f32 {
        (self.size * 0.244).round()
    }
}

enum Cmd {
    Fill { r: R, clip: R, radius: [f32; 4], color: Color },
    Border { r: R, radius: [f32; 4], widths: [f32; 4], colors: [Color; 4], dashed: bool },
    Text { r: R, font: Font, color: Color, s: String },
    Picture { r: R, clip: R, radius: [f32; 4], origin: R, repeat: i32, url: String },
    Marker { r: R, font: Font, color: Color, kind: i32, index: i32 },
    Gradient { r: R, radius: [f32; 4], line: [f32; 4], from: Color, to: Color, radial: bool },
    Clip(R),
    Unclip,
}

/// The state litehtml calls back into; boxed, so that its address stays.
struct Host {
    text: Text,
    fonts: Vec<Font>,
    sizes: HashMap<String, (f32, f32)>,
    /// Every picture asked for, in order.
    asked: Vec<String>,
    images: Vec<tidy::Image>,
    list: Vec<Cmd>,
}

fn color(v: u32) -> Color {
    Color::from_rgba8((v >> 24) as u8, (v >> 16) as u8, (v >> 8) as u8, v as u8)
}

fn rect(v: [f32; 4]) -> R {
    let f = |v: f32| if v.is_finite() { v.clamp(-1e6, 1e6) } else { 0.0 };
    (f(v[0]), f(v[1]), f(v[2]).max(0.0), f(v[3]).max(0.0))
}

/// # Safety
/// `s` is null or a C string that lives through the call.
unsafe fn string(s: *const c_char) -> String {
    if s.is_null() { String::new() } else { CStr::from_ptr(s).to_string_lossy().into_owned() }
}

// SAFETY of all four: litehtml only calls while `Page` holds the box `me` points to,
// from the thread that made the call into it, and never two at once.
extern "C" fn on_font(me: *mut c_void, family: *const c_char, size: f32, weight: i32, italic: i32, line: i32, m: *mut f32) -> i32 {
    let (me, family) = unsafe { (&mut *(me as *mut Host), string(family)) };
    // What kind of face the list is about: its last name says it when it is a plain one.
    let names: Vec<&str> = family.split(',').map(|f| f.trim().trim_matches(['"', '\''])).filter(|f| !f.is_empty()).collect();
    let named = names.iter().find(|f| ["monospace", "serif", "sans-serif"].contains(&f.to_ascii_lowercase().as_str())).or(names.first()).map_or(String::new(), |f| match f.to_ascii_lowercase().as_str() {
        "monospace" => "Roboto Mono".into(),
        "serif" => "Roboto Serif".into(),
        "sans-serif" => "Roboto".into(),
        _ => f.to_string(),
    });
    let size = if size.is_finite() { size.clamp(0.0, 400.0) } else { 16.0 };
    let font = Font { face: Weight::of(&named, weight >= 600, italic != 0), size, line };
    let out = unsafe { std::slice::from_raw_parts_mut(m, 4) };
    out.copy_from_slice(&[font.ascent(), font.descent(), size * 0.528, me.text.width("0", size, font.face)]);
    match me.fonts.iter().position(|f| *f == font) {
        Some(i) => i as i32,
        None => {
            me.fonts.push(font);
            me.fonts.len() as i32 - 1
        }
    }
}

extern "C" fn on_width(me: *mut c_void, s: *const c_char, font: i32) -> f32 {
    let (me, s) = unsafe { (&mut *(me as *mut Host), string(s)) };
    me.fonts.get(font as usize).map_or(0.0, |f| me.text.width(&s, f.size, f.face))
}

extern "C" fn on_picture(me: *mut c_void, url: *const c_char, w: *mut f32, h: *mut f32) -> i32 {
    let (me, url) = unsafe { (&mut *(me as *mut Host), string(url)) };
    let image = place(&url).and_then(|i| me.images.get(i));
    let url = image.map_or(url, |i| i.url.clone());
    // One that is not here takes a line, with what it says of itself.
    let known = me.sizes.get(&url).copied().or_else(|| {
        let i = image.filter(|i| !i.alt.is_empty())?;
        let own = me.text.width(&i.alt, ALT, Weight::Regular) + 12.0;
        Some((if i.width > 0.0 { i.width } else if i.fluid { 600.0 } else { own.min(560.0) }, 26.0))
    });
    if !me.asked.contains(&url) && me.asked.len() < 500 {
        me.asked.push(url);
    }
    let Some((pw, ph)) = known else { return 0 };
    unsafe {
        *w = pw;
        *h = ph;
    }
    1
}

extern "C" fn on_draw(me: *mut c_void, c: *const RawCmd) {
    let (me, c) = unsafe { (&mut *(me as *mut Host), &*c) };
    if me.list.len() > 200_000 {
        return;
    }
    let (r, clip) = (rect(c.rect), rect(c.clip));
    let font = usize::try_from(c.font).ok().and_then(|i| me.fonts.get(i)).copied();
    let cmd = match c.kind {
        0 => Cmd::Fill { r, clip, radius: c.radius, color: color(c.color) },
        // 4 and 5 are dotted and dashed.
        1 => Cmd::Border { r, radius: c.radius, widths: c.widths, colors: c.colors.map(color), dashed: matches!(c.flags, 2 | 3) },
        2 => match font {
            Some(font) => Cmd::Text { r, font, color: color(c.color), s: unsafe { string(c.text) } },
            None => return,
        },
        3 => Cmd::Picture { r, clip, radius: c.radius, origin: rect(c.widths), repeat: c.flags, url: unsafe { string(c.text) } },
        4 => match font {
            Some(font) => Cmd::Marker { r, font, color: color(c.color), kind: c.flags, index: c.color2 as i32 },
            None => return,
        },
        5 => Cmd::Clip(r),
        6 => Cmd::Unclip,
        7 => Cmd::Gradient { r, radius: c.radius, line: c.widths, from: color(c.color), to: color(c.color2), radial: c.flags == 1 },
        _ => return,
    };
    me.list.push(cmd);
}

/// The size of the words that stand for a missing picture.
const ALT: f32 = 13.0;

/// Which `img` of the mail an address stands for.
fn place(url: &str) -> Option<usize> {
    url.strip_prefix("lm:")?.parse().ok()
}

pub struct Page {
    raw: *mut RawPage,
    host: Box<Host>,
    html: CString,
    sheet: CString,
    /// The width it was last laid out for.
    view: f32,
    /// As it came out, before `scale`.
    size: (f32, f32),
    /// Below 1 when the mail is wider than the room.
    scale: f32,
    /// How many pictures from the web it names.
    pub remote: usize,
}

impl Page {
    /// Reads `html`; none when it is not worth it (nothing to lay out, or far
    /// too much): the app then shows the mail as text.
    pub fn new(html: &str) -> Option<Page> {
        let t = tidy::tidy(html)?;
        let host = Box::new(Host { text: Text::new(), fonts: Vec::new(), sizes: HashMap::new(), asked: Vec::new(), images: t.images, list: Vec::new() });
        let html = CString::new(t.html.replace('\0', "")).ok()?;
        let sheet = CString::new(t.sheet).ok()?;
        Some(Page { raw: std::ptr::null_mut(), host, html, sheet, view: 0.0, size: (0.0, 0.0), scale: 1.0, remote: t.remote })
    }

    fn open(&mut self, view: f32) -> bool {
        unsafe { lm_close(self.raw) };
        self.host.fonts.clear();
        let raw = RawHost { me: &mut *self.host as *mut Host as *mut c_void, font: on_font, width: on_width, picture: on_picture, draw: on_draw };
        self.raw = unsafe { lm_open(self.html.as_ptr(), self.sheet.as_ptr(), &raw, view) };
        !self.raw.is_null()
    }

    /// Lays the mail out `room` wide. `sizes`: the pictures there are, by address.
    /// Returns the height it takes.
    pub fn layout(&mut self, room: f32, sizes: &HashMap<String, (f32, f32)>) -> Option<f32> {
        let room = room.max(80.0).floor();
        if (self.raw.is_null() || self.host.sizes != *sizes) && {
            self.host.sizes.clone_from(sizes);
            !self.open(room)
        } {
            return None;
        }
        let (mut w, mut h) = (0.0, 0.0);
        self.host.list.clear();
        if unsafe { lm_layout(self.raw, room, &mut w, &mut h) } == 0 || unsafe { lm_draw(self.raw) } == 0 {
            return None;
        }
        self.view = room;
        self.size = (w.max(room), h);
        self.scale = (room / w.max(1.0)).clamp(0.35, 1.0);
        Some(self.height())
    }

    pub fn height(&self) -> f32 {
        (self.size.1 * self.scale).ceil()
    }

    /// The addresses of the pictures it wants.
    pub fn pictures(&self) -> &[String] {
        &self.host.asked
    }

    /// What it draws from pictures and how large, from its top left corner.
    pub fn placed(&self) -> Vec<(String, R)> {
        let mut v = Vec::new();
        for c in &self.host.list {
            if let Cmd::Picture { origin, url, .. } = c {
                let url = place(url).and_then(|i| self.host.images.get(i)).map_or(url, |i| &i.url);
                v.push((url.clone(), self.at((0.0, 0.0), *origin)));
            }
        }
        v
    }

    /// The link at a point of the page.
    pub fn link(&mut self, x: f32, y: f32) -> Option<String> {
        if self.raw.is_null() {
            return None;
        }
        let p = unsafe { lm_link(self.raw, x / self.scale, y / self.scale) };
        (!p.is_null()).then(|| unsafe { string(p) }).filter(|l| !l.is_empty())
    }

    /// Paints it with its top left corner at `x`, `y`. `picture`: one by its address.
    pub fn paint<'p>(&self, cv: &mut Canvas, text: &mut Text, x: f32, y: f32, picture: &dyn Fn(&str) -> Option<&'p Pixmap>) {
        self.run(cv, text, (x, y), picture, 0, self.host.list.len());
    }

    fn at(&self, o: (f32, f32), r: R) -> R {
        let k = self.scale;
        // Edges on whole pixels, so that cells side by side leave no seam.
        let (x0, y0) = ((o.0 + r.0 * k).round(), (o.1 + r.1 * k).round());
        let (x1, y1) = ((o.0 + (r.0 + r.2) * k).round(), (o.1 + (r.1 + r.3) * k).round());
        (x0, y0, x1 - x0, y1 - y0)
    }

    fn run<'p>(&self, cv: &mut Canvas, text: &mut Text, o: (f32, f32), picture: &dyn Fn(&str) -> Option<&'p Pixmap>, mut i: usize, end: usize) {
        let k = self.scale;
        while i < end {
            let c = &self.host.list[i];
            i += 1;
            match c {
                Cmd::Clip(r) => {
                    let r = self.at(o, *r);
                    let end = self.closing(i);
                    if r.2 >= 1.0 && r.3 >= 1.0 {
                        clipped(cv, r, |cv| self.run(cv, text, o, picture, i, end));
                    }
                    i = end;
                }
                Cmd::Unclip => {}
                Cmd::Fill { r, clip, radius, color } => {
                    let (r, clip) = (self.at(o, *r), self.at(o, *clip));
                    let r = both(r, clip);
                    if cv.visible(r.0, r.1, r.2, r.3) {
                        shape(cv, r, radius.map(|v| v * k), &solid(*color));
                    }
                }
                Cmd::Gradient { r, radius, line, from, to, radial } => {
                    let r = self.at(o, *r);
                    let at = |x: f32, y: f32| Point::from_xy(o.0 + x * k, o.1 + y * k);
                    let stops = vec![GradientStop::new(0.0, *from), GradientStop::new(1.0, *to)];
                    let shader = if *radial {
                        RadialGradient::new(at(line[0], line[1]), at(line[0], line[1]), (line[2].max(line[3]) * k).max(1.0), stops, SpreadMode::Pad, Transform::identity())
                    } else {
                        LinearGradient::new(at(line[0], line[1]), at(line[2], line[3]), stops, SpreadMode::Pad, Transform::identity())
                    };
                    let mut p = solid(*from);
                    if let Some(s) = shader {
                        p.shader = s;
                    }
                    shape(cv, r, radius.map(|v| v * k), &p);
                }
                Cmd::Border { r, radius, widths, colors, dashed } => self.border(cv, self.at(o, *r), radius.map(|v| v * k), widths.map(|w| (w * k).max(if w > 0.0 { 1.0 } else { 0.0 })), colors, *dashed),
                Cmd::Text { r, font, color, s } => {
                    let (x, y, w, h) = (o.0 + r.0 * k, o.1 + r.1 * k, r.2 * k, r.3 * k);
                    if !cv.visible(x, y, w, h) {
                        continue;
                    }
                    let base = o.1 + (r.1 + r.3 - font.descent()) * k;
                    text.draw(cv, s, x, base, font.size * k, font.face, *color);
                    let thick = (font.size * k / 14.0).max(1.0).round();
                    for (bit, dy) in [(1, 0.12), (2, -0.9), (4, -0.3)] {
                        if font.line & bit != 0 {
                            fill_rect(cv, x, (base + font.size * k * dy).round(), w, thick, *color);
                        }
                    }
                }
                Cmd::Marker { r, font, color, kind, index } => {
                    let (x, y, w, h) = self.at(o, *r);
                    match kind {
                        1..=3 => shape(cv, (x, y, w.max(4.0), h.max(4.0)), if *kind == 3 { [0.0; 4] } else { [w.max(4.0) / 2.0; 4] }, &solid(*color)),
                        _ => {
                            let s = format!("{index}.");
                            text.draw_right(cv, &s, x + w, y + h - font.descent() * k, font.size * k, font.face, *color);
                        }
                    }
                }
                Cmd::Picture { r, clip, radius, origin, repeat, url } => {
                    let r = both(self.at(o, *r), self.at(o, *clip));
                    if !cv.visible(r.0, r.1, r.2, r.3) || r.2 < 1.0 || r.3 < 1.0 {
                        continue;
                    }
                    let image = place(url).and_then(|i| self.host.images.get(i));
                    let Some(pm) = picture(image.map_or(url, |i| &i.url)) else {
                        // A missing background shows the colour under it.
                        if let Some(i) = image.filter(|_| r.2 > 2.0 && r.3 > 2.0) {
                            shape(cv, r, radius.map(|v| v * k), &solid(Color::from_rgba8(128, 132, 142, 36)));
                            let size = ALT * k;
                            if r.3 >= size * 1.3 && r.2 > size * 3.0 {
                                let s = text.fit(&i.alt, size, Weight::Regular, r.2 - 8.0 * k);
                                text.draw_center(cv, &s, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0 + size * 0.36, size, Weight::Regular, Color::from_rgba8(110, 114, 124, 255));
                            }
                        }
                        continue;
                    };
                    let one = self.at(o, *origin);
                    let round = radius.iter().fold(0.0f32, |a, b| a.max(*b)) * k;
                    if round > 0.5 && *repeat == 3 {
                        // Its corners go before it is drawn, at the pixmap's own scale.
                        let mut own = pm.clone();
                        lite_ui::canvas::round_corners(&mut own, round * pm.width() as f32 / one.2.max(1.0));
                        blend_scaled(cv, own.as_ref(), one, 1.0);
                        continue;
                    }
                    clipped(cv, r, |cv| {
                        // 0 both ways, 1 across, 2 down, 3 once.
                        let (nx, ny) = (matches!(repeat, 0 | 1), matches!(repeat, 0 | 2));
                        let (sx, sy) = (if nx { r.2 / one.2.max(8.0) } else { 0.0 }, if ny { r.3 / one.3.max(8.0) } else { 0.0 });
                        for j in 0..=(sy.ceil() as i32).min(200) {
                            for i in 0..=(sx.ceil() as i32).min(200) {
                                blend_scaled(cv, pm.as_ref(), (one.0 + i as f32 * one.2, one.1 + j as f32 * one.3, one.2, one.3), 1.0);
                            }
                        }
                    });
                }
            }
        }
    }

    /// Where the clip opened before `i` ends.
    fn closing(&self, i: usize) -> usize {
        let mut open = 1;
        for (j, c) in self.host.list.iter().enumerate().skip(i) {
            match c {
                Cmd::Clip(_) => open += 1,
                Cmd::Unclip => open -= 1,
                _ => {}
            }
            if open == 0 {
                return j;
            }
        }
        self.host.list.len()
    }

    fn border(&self, cv: &mut Canvas, r: R, radius: [f32; 4], w: [f32; 4], c: &[Color; 4], dashed: bool) {
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        let round = radius.iter().fold(0.0f32, |a, b| a.max(*b)).min(r.2 / 2.0).min(r.3 / 2.0);
        if round > 0.0 && !dashed && c.iter().all(|v| *v == c[0]) && w.iter().all(|v| *v > 0.0) {
            // The ring between two rounded boxes.
            let inner = (r.0 + w[3], r.1 + w[0], (r.2 - w[1] - w[3]).max(0.0), (r.3 - w[0] - w[2]).max(0.0));
            let thin = w.iter().fold(f32::MAX, |a, b| a.min(*b));
            lite_ui::canvas::fill_ring(cv, (r.0, r.1, r.2, r.3, round), (inner.0, inner.1, inner.2, inner.3, (round - thin).max(0.0)), c[0]);
            return;
        }
        let sides = [(r.0, r.1, r.2, w[0]), (r.0 + r.2 - w[1], r.1, w[1], r.3), (r.0, r.1 + r.3 - w[2], r.2, w[2]), (r.0, r.1, w[3], r.3)];
        for (i, s) in sides.into_iter().enumerate() {
            if w[i] <= 0.0 || c[i].alpha() == 0.0 {
                continue;
            }
            if !dashed {
                fill_rect(cv, s.0, s.1, s.2, s.3, c[i]);
                continue;
            }
            let (across, step) = (i % 2 == 0, (w[i] * 3.0).max(3.0));
            let len = if across { s.2 } else { s.3 };
            let mut at = 0.0;
            while at < len {
                let n = step.min(len - at);
                if across { fill_rect(cv, s.0 + at, s.1, n, s.3, c[i]) } else { fill_rect(cv, s.0, s.1 + at, s.2, n, c[i]) }
                at += step * 2.0;
            }
        }
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        unsafe { lm_close(self.raw) };
    }
}

fn both(a: R, b: R) -> R {
    let (x, y) = (a.0.max(b.0), a.1.max(b.1));
    (x, y, ((a.0 + a.2).min(b.0 + b.2) - x).max(0.0), ((a.1 + a.3).min(b.1 + b.3) - y).max(0.0))
}

fn solid(c: Color) -> Paint<'static> {
    lite_ui::canvas::paint(c)
}

/// A box with its corners, filled.
fn shape(cv: &mut Canvas, r: R, radius: [f32; 4], p: &Paint) {
    if r.2 <= 0.0 || r.3 <= 0.0 {
        return;
    }
    let k = radius.iter().fold(0.0f32, |a, b| a.max(*b)).min(r.2 / 2.0).min(r.3 / 2.0);
    if k > 0.0 {
        if let Some(path) = rrect_path(r.0, r.1, r.2, r.3, k) {
            cv.fill_path(&path, p, FillRule::Winding, Transform::identity(), None);
        }
    } else if let Some(q) = lite_ui::tiny_skia::Rect::from_xywh(r.0, r.1, r.2, r.3) {
        cv.fill_rect(q, p, Transform::identity(), None);
    }
}
