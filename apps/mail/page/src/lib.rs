//! A mail as its sender laid it out.
//!
//! litehtml reads the HTML and CSS and places everything; lite-ui measures and
//! draws. A page is laid out for a width into a list of things to draw, in
//! order; painting replays the ones that show. Nothing is fetched here: the
//! app gives the pictures it has, by address.
//!
//! Mail comes from anyone, so litehtml never runs in the app: a process of its
//! own reads the mail (see `child`), with no files, no network and nothing of
//! the app's memory. It asks for the sizes of words over a socket and answers
//! with the list, which is taken as what a stranger says.

mod child;
mod tidy;
mod wire;

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::process::Child;
use std::time::{Duration, Instant};

pub use child::{serve, FLAG};
use wire::{Reader, Writer};

use lite_ui::canvas::{clipped, fill_rect, rrect_path};
use lite_ui::image::blend_scaled;
use lite_ui::tiny_skia::{Color, FillRule, GradientStop, LinearGradient, Paint, Pixmap, Point, RadialGradient, SpreadMode, Transform};
use lite_ui::{Canvas, Text, Weight, R};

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

fn color(v: u32) -> Color {
    Color::from_rgba8((v >> 24) as u8, (v >> 16) as u8, (v >> 8) as u8, v as u8)
}

fn rect(v: [f32; 4]) -> R {
    (v[0], v[1], v[2].max(0.0), v[3].max(0.0))
}

/// The size of the words that stand for a missing picture.
const ALT: f32 = 13.0;

/// Which `img` of the mail an address stands for.
fn place(url: &str) -> Option<usize> {
    url.strip_prefix("lm:")?.parse().ok()
}

/// The longest a mail may take, for all it asks: the app waits for it.
const PATIENCE: Duration = Duration::from_millis(2500);
/// The most one answer may hold.
const FRAME: usize = 48 << 20;
const CMDS: usize = 200_000;

/// The process that lays one mail out.
struct Engine {
    child: Option<Child>,
    io: UnixStream,
}

impl Drop for Engine {
    fn drop(&mut self) {
        if let Some(c) = &mut self.child {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Engine {
    fn start() -> io::Result<Engine> {
        let (io, theirs) = UnixStream::pair()?;
        #[cfg(test)]
        {
            std::thread::spawn(move || child::talk(theirs));
            Ok(Engine { child: None, io })
        }
        #[cfg(not(test))]
        {
            use std::process::{Command, Stdio};
            // The program that runs now, even when an update has replaced its file.
            let child = Command::new("/proc/self/exe").arg(FLAG).env_clear().current_dir("/").stdin(Stdio::from(std::os::fd::OwnedFd::from(theirs))).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
            Ok(Engine { child: Some(child), io })
        }
    }

    fn send(&mut self, w: &Writer, end: Instant) -> io::Result<()> {
        self.io.set_write_timeout(Some(left(end)?))?;
        self.io.write_all(&(w.0.len() as u32).to_le_bytes())?;
        self.io.write_all(&w.0)
    }

    /// Fills `buf`, however slowly it comes, but not after `end`.
    fn fill(&mut self, mut buf: &mut [u8], end: Instant) -> io::Result<()> {
        while !buf.is_empty() {
            self.io.set_read_timeout(Some(left(end)?))?;
            match self.io.read(buf) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => buf = &mut buf[n..],
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn receive(&mut self, end: Instant) -> io::Result<Vec<u8>> {
        let mut len = [0; 4];
        self.fill(&mut len, end)?;
        let len = u32::from_le_bytes(len) as usize;
        if len > FRAME {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut v = vec![0; len];
        self.fill(&mut v, end)?;
        Ok(v)
    }
}

fn left(end: Instant) -> io::Result<Duration> {
    end.checked_duration_since(Instant::now()).filter(|d| *d > Duration::from_millis(1)).ok_or_else(|| io::ErrorKind::TimedOut.into())
}

/// What the app knows of the mail, to answer the engine with.
struct Host {
    text: Text,
    fonts: Vec<Font>,
    sizes: HashMap<String, (f32, f32)>,
    /// Every picture asked for, in order.
    asked: Vec<String>,
    images: Vec<tidy::Image>,
    list: Vec<Cmd>,
}

pub struct Page {
    engine: Option<Engine>,
    host: Host,
    html: String,
    sheet: String,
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
        let host = Host { text: Text::new(), fonts: Vec::new(), sizes: HashMap::new(), asked: Vec::new(), images: t.images, list: Vec::new() };
        Some(Page { engine: None, host, html: t.html.replace('\0', ""), sheet: t.sheet, size: (0.0, 0.0), scale: 1.0, remote: t.remote })
    }

    /// Lays the mail out `room` wide. `sizes`: the pictures there are, by address.
    /// Returns the height it takes; none when the engine could not, or took too long.
    pub fn layout(&mut self, room: f32, sizes: &HashMap<String, (f32, f32)>) -> Option<f32> {
        let room = room.max(80.0).floor();
        match self.lay(room, sizes) {
            Ok((w, h)) => {
                self.size = (w.max(room), h);
                self.scale = (room / w.max(1.0)).clamp(0.35, 1.0);
                Some(self.height())
            }
            Err(_) => {
                self.engine = None;
                None
            }
        }
    }

    fn lay(&mut self, room: f32, sizes: &HashMap<String, (f32, f32)>) -> io::Result<(f32, f32)> {
        let end = Instant::now() + PATIENCE;
        let fresh = self.engine.is_none();
        let mut e = match self.engine.take() {
            Some(e) => e,
            None => Engine::start()?,
        };
        let mut w = Writer::new(wire::LAY);
        w.f32(room);
        w.u32(u32::from(fresh || self.host.sizes != *sizes));
        self.host.sizes.clone_from(sizes);
        let known = self.host.known();
        w.u32(known.len() as u32);
        for (url, (pw, ph)) in &known {
            w.str(url);
            w.f32(*pw);
            w.f32(*ph);
        }
        w.str(if fresh { &self.html } else { "" });
        w.str(if fresh { &self.sheet } else { "" });
        if fresh {
            self.host.fonts.clear();
        }
        e.send(&w, end)?;
        loop {
            let got = e.receive(end)?;
            let bad = || io::Error::from(io::ErrorKind::InvalidData);
            let mut r = Reader::new(&got);
            match r.kind().ok_or_else(bad)? {
                wire::FONT => {
                    let a = self.host.font(&mut r).ok_or_else(bad)?;
                    e.send(&a, end)?;
                }
                wire::WIDTH => {
                    let a = self.host.width(&mut r).ok_or_else(bad)?;
                    e.send(&a, end)?;
                }
                wire::DONE => {
                    let size = self.host.take(&mut r).ok_or_else(bad)?;
                    self.engine = Some(e);
                    return Ok(size);
                }
                _ => return Err(bad()),
            }
        }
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
        let end = Instant::now() + PATIENCE;
        let e = self.engine.as_mut()?;
        let mut w = Writer::new(wire::LINK);
        w.f32(x / self.scale);
        w.f32(y / self.scale);
        let got = e.send(&w, end).and_then(|()| e.receive(end)).ok()?;
        let mut r = Reader::new(&got);
        (r.kind()? == wire::LINK).then(|| r.str()).flatten().filter(|l| ["http://", "https://", "mailto:"].iter().any(|p| l.trim().to_ascii_lowercase().starts_with(p)))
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

impl Host {
    fn font(&mut self, r: &mut Reader) -> Option<Writer> {
        let family = r.str()?;
        let (size, weight, italic, line) = (r.f32()?, r.i32()?, r.i32()?, r.i32()?);
        // What kind of face the list is about: its last name says it when it is a plain one.
        let names: Vec<&str> = family.split(',').map(|f| f.trim().trim_matches(['"', '\''])).filter(|f| !f.is_empty()).collect();
        let plain = |f: &&&str| ["monospace", "serif", "sans-serif"].contains(&f.to_ascii_lowercase().as_str());
        let named = names.iter().find(plain).or(names.first()).map_or("", |f| match f.to_ascii_lowercase().as_str() {
            "monospace" => "mono",
            "serif" => "serif",
            "sans-serif" => "",
            _ => f,
        });
        let size = size.clamp(0.0, 400.0);
        let font = Font { face: Weight::of(named, weight >= 600, italic != 0), size, line };
        let i = self.fonts.iter().position(|f| *f == font).unwrap_or_else(|| {
            self.fonts.push(font);
            self.fonts.len() - 1
        });
        if self.fonts.len() > 4000 {
            return None;
        }
        let mut w = Writer::new(wire::FONT);
        w.u32(i as u32);
        for v in [font.ascent(), font.descent(), size * 0.528, self.text.width("0", size, font.face)] {
            w.f32(v);
        }
        Some(w)
    }

    fn width(&mut self, r: &mut Reader) -> Option<Writer> {
        let f = *self.fonts.get(r.u32()? as usize)?;
        let mut w = Writer::new(wire::WIDTH);
        w.f32(self.text.width(&r.str()?, f.size, f.face));
        Some(w)
    }

    /// The sizes the engine is told: the pictures there are, and for the others
    /// a line with what they say of themselves.
    fn known(&self) -> Vec<(String, (f32, f32))> {
        let mut v: Vec<(String, (f32, f32))> = self.sizes.iter().map(|(u, s)| (u.clone(), *s)).collect();
        for (n, i) in self.images.iter().enumerate() {
            let size = self.sizes.get(&i.url).copied().or_else(|| {
                let own = || self.text.width(&i.alt, ALT, Weight::Regular) + 12.0;
                (!i.alt.is_empty()).then(|| (if i.width > 0.0 { i.width } else if i.fluid { 600.0 } else { own().min(560.0) }, 26.0))
            });
            if let Some(s) = size {
                v.push((format!("lm:{n}"), s));
            }
        }
        v
    }

    /// What the engine made: the size of it all, the pictures it asked for and the list.
    fn take(&mut self, r: &mut Reader) -> Option<(f32, f32)> {
        let size = (r.f32()?.clamp(0.0, 100_000.0), r.f32()?.clamp(0.0, 400_000.0));
        self.asked.clear();
        for _ in 0..r.u32()?.min(500) {
            let url = r.str()?;
            let url = place(&url).and_then(|i| self.images.get(i)).map_or(url, |i| i.url.clone());
            if !self.asked.contains(&url) {
                self.asked.push(url);
            }
        }
        let n = r.u32()? as usize;
        if n > CMDS {
            return None;
        }
        self.list.clear();
        for _ in 0..n {
            let (kind, font, ink, ink2, flags) = (r.i32()?, r.u32()?, r.u32()?, r.u32()?, r.i32()?);
            let mut four = || -> Option<[f32; 4]> { Some([r.f32()?, r.f32()?, r.f32()?, r.f32()?].map(|v| v.clamp(-1e6, 1e6))) };
            let (b, clip, radius, widths) = (four()?, four()?, four()?, four()?);
            let colors = [r.u32()?, r.u32()?, r.u32()?, r.u32()?].map(color);
            let s = r.str()?;
            let (b, clip) = (rect(b), rect(clip));
            let radius = radius.map(|v| v.max(0.0));
            self.list.push(match kind {
                0 => Cmd::Fill { r: b, clip, radius, color: color(ink) },
                // 4 and 5 are dotted and dashed.
                1 => Cmd::Border { r: b, radius, widths: widths.map(|v| v.max(0.0)), colors, dashed: matches!(flags, 2 | 3) },
                2 => Cmd::Text { r: b, font: *self.fonts.get(font as usize)?, color: color(ink), s },
                3 => Cmd::Picture { r: b, clip, radius, origin: rect(widths), repeat: flags, url: s },
                4 => Cmd::Marker { r: b, font: *self.fonts.get(font as usize)?, color: color(ink), kind: flags, index: ink2 as i32 },
                5 => Cmd::Clip(b),
                6 => Cmd::Unclip,
                7 => Cmd::Gradient { r: b, radius, line: widths, from: color(ink), to: color(ink2), radial: flags == 1 },
                _ => return None,
            });
        }
        Some(size)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn page(html: &str) -> Page {
        Page::new(html).unwrap()
    }

    #[test]
    fn a_page_is_laid_out_and_its_link_found() {
        let mut p = page(r#"<table width=300 cellpadding=0 cellspacing=0><tr><td height=40><a href="https://e.x/" style="display:block;height:40px">Go</a></td></tr></table>"#);
        let h = p.layout(400.0, &HashMap::new()).unwrap();
        assert!((40.0..60.0).contains(&h), "{h}");
        assert_eq!(p.link(10.0, 10.0).as_deref(), Some("https://e.x/"));
        assert_eq!(p.link(390.0, 10.0), None);
        // Another width, on the engine that is there.
        assert!(p.layout(200.0, &HashMap::new()).is_some());
        assert!(p.scale < 1.0, "300 px in 200");
    }

    #[test]
    fn a_picture_that_comes_makes_room() {
        let mut p = page(r#"<img src="cid:a">"#);
        let before = p.layout(400.0, &HashMap::new()).unwrap();
        assert_eq!(p.pictures(), ["cid:a"]);
        let after = p.layout(400.0, &HashMap::from([("cid:a".to_string(), (100.0, 80.0))])).unwrap();
        assert!(after >= before + 70.0, "{before} {after}");
        assert_eq!(p.placed()[0].0, "cid:a");
        assert_eq!((p.placed()[0].1 .2, p.placed()[0].1 .3), (100.0, 80.0));
    }

    #[test]
    fn what_the_engine_says_is_not_trusted() {
        let mut h = page("<p>x</p>").host;
        // A text in a font nobody asked for.
        let mut w = Writer::new(wire::DONE);
        w.f32(10.0);
        w.f32(f32::NAN);
        w.u32(0);
        w.u32(1);
        w.u32(2);
        w.u32(99);
        for _ in 0..23 {
            w.u32(0);
        }
        w.str("x");
        let mut r = Reader::new(&w.0);
        r.kind();
        assert!(h.take(&mut r).is_none());
        // Cut short, or more than it holds.
        let mut r = Reader::new(&w.0[..9]);
        r.kind();
        assert!(h.take(&mut r).is_none());
    }
}
