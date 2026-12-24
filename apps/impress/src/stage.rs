//! Slides on a canvas: the background, the layout's text, pictures, tables, text
//! boxes and shapes, from the same description the file writers use
//! (`lite_compat::odp_spec`). One painter for the stage, the thumbnails, full screen,
//! the widget and the PDF.

use std::collections::HashMap;
use std::rc::Rc;

use lite_compat::odp_spec::{self as spec, Background, Palette, TextBox, VAlign};
use lite_impress_core::foreign::Paint;
use lite_impress_core::geometry::Shade;
use lite_impress_core::model::{self, DeckSlide, Element, PAGE_W};
use lite_impress_core::package::{contain_box, cover_crop, Picture};
use lite_ui::boxtext::{self, Style};
use lite_ui::canvas::{self, fill_rect, fill_rrect, Canvas};
use lite_ui::color::fade;
use lite_ui::pages;
use lite_ui::text::{Metrics, Text, Weight};
use lite_ui::tiny_skia::{Color, FillRule, GradientStop, LineCap, LinearGradient, PathBuilder, Pixmap, Point, Rect, SpreadMode, Stroke, Transform};
use lite_ui::R;

use crate::deck::{field, Pictures, State};
use crate::foreign;

/// Dots of a picture small enough to be made while painting.
const SMALL: u64 = 96 * 96;
/// Pictures and backgrounds kept, in bytes.
const KEPT: usize = 16 << 20;
/// Inside a text box and a table cell.
pub const PAD: f32 = 4.0;

pub fn hex(s: &str) -> Color {
    let n = u32::from_str_radix(s.trim_start_matches('#'), 16).unwrap_or(0);
    Color::from_rgba8((n >> 16) as u8, (n >> 8) as u8, n as u8, 255)
}

/// A box of the layout as it shows on this slide.
#[derive(Clone, Copy)]
pub struct Field {
    pub name: &'static str,
    /// In page units.
    pub r: R,
    pub style: Style,
    pub shrink: bool,
}

fn weight(w: u16) -> Weight {
    if w >= 500 { Weight::Medium } else { Weight::Regular }
}

fn field_of(t: &TextBox, side: &str, p: &Palette) -> Field {
    let (x, w) = model::side_box(side, t.x, t.w, false);
    let style = Style {
        size: t.size as f32,
        weight: weight(t.weight),
        line: t.line as f32,
        color: hex(p.get(t.color)),
        align: u8::from(t.center),
        valign: match t.valign {
            VAlign::Top => 0,
            VAlign::Middle => 1,
            VAlign::Bottom => 2,
        },
        bullets: t.list.then(|| (spec::BULLET_INDENT_PX as f32, hex(&p.accent))),
        gap: t.gap as f32,
        shrink: if t.shrink { spec::MIN_FIT as f32 } else { 1.0 },
        spacing: t.tracking as f32,
    };
    Field { name: t.field, r: (x as f32, t.y as f32, w as f32, t.h as f32), style, shrink: t.shrink }
}

/// The boxes one can type in.
pub fn fields(s: &DeckSlide, theme: &str) -> Vec<Field> {
    let p = spec::palette(theme);
    spec::layout(&s.base.layout).texts.iter().filter(|t| t.literal.is_none()).map(|t| field_of(t, &s.image_side, &p)).collect()
}

/// How far a slide's text must shrink to fit its boxes (`Slide::fit`).
pub fn fit(s: &DeckSlide, m: &impl Metrics) -> f64 {
    let mut k = 1.0f32;
    for f in fields(s, "aurora").iter().filter(|f| f.shrink) {
        k = k.min(boxtext::layout(&field(s, f.name), &f.style, f.r.2, f.r.3, m).scale);
    }
    f64::from(k)
}

/// Whether the slide's text sits on a dark ground.
pub fn dark(s: &DeckSlide) -> bool {
    spec::layout(&s.base.layout).dark
}

/// The style of an object's text (a text box, a shape's label).
pub fn text_style(e: &Element, p: &Palette, dark: bool) -> Style {
    let c = model::resolve_color(if e.color.is_empty() { "auto" } else { &e.color }, p, dark).unwrap_or_else(|| p.ink.clone());
    Style {
        size: e.size.max(6.0) as f32,
        weight: match (e.bold, e.italic) {
            (true, true) => Weight::MediumItalic,
            (true, false) => Weight::Medium,
            (false, true) => Weight::Italic,
            _ => Weight::Regular,
        },
        line: 1.3,
        align: match e.align.as_str() {
            "center" => 1,
            "right" => 2,
            _ => 0,
        },
        valign: match e.valign.as_str() {
            "middle" => 1,
            "bottom" => 2,
            _ => u8::from(e.kind == "shape"),
        },
        ..Style::new(20.0, hex(&c))
    }
}

/// The style of a table's cells.
pub fn cell_style(e: &Element, p: &Palette, dark: bool, head: bool) -> Style {
    let c = model::table_colors(p, dark);
    Style { weight: if head { Weight::Medium } else { Weight::Regular }, line: 1.25, valign: 1, ..Style::new(e.size.max(6.0) as f32, hex(if head { &c.head_text } else { &c.text })) }
}

/// The box of cell (`r`, `c`) of a table, in page units.
pub fn cell(e: &Element, r: usize, c: usize) -> R {
    let (rows, cols) = (e.rows.len().max(1) as f32, e.rows.first().map_or(1, Vec::len).max(1) as f32);
    let (w, h) = (e.w as f32 / cols, e.h as f32 / rows);
    (e.x as f32 + w * c as f32, e.y as f32 + h * r as f32, w, h)
}

pub fn rect(e: &Element) -> R {
    (e.x as f32, e.y as f32, e.w as f32, e.h as f32)
}

/// What the painter leaves out or adds.
#[derive(Clone, Copy, Default)]
pub struct Show<'a> {
    /// Editing: empty fields say what they are for.
    pub hints: Option<&'a dyn Fn(&str) -> &'static str>,
    /// The field being typed in, painted by its editor.
    pub without: Option<&'a str>,
    /// The object whose text is being typed in (and the cell of a table).
    pub without_text: Option<(usize, Option<(usize, usize)>)>,
    /// Only the first bullets (a build in full screen).
    pub bullets: Option<usize>,
    /// What waits for a later click on another program's slide: objects by their number in
    /// the file, with a paragraph or the whole.
    pub builds: Option<&'a [(usize, Option<usize>)]>,
}

#[derive(Default)]
pub struct Stage {
    /// What was made, with the painting that used it last.
    grounds: HashMap<(String, String, u32, u32), (u64, Rc<Pixmap>)>,
    pictures: HashMap<Key, (u64, Option<Rc<Pixmap>>)>,
    bytes: usize,
    painting: u64,
    /// Pictures still to be made, for a window that does not wait for them; without it
    /// they are made while the slide is painted.
    pub later: Option<Later>,
    /// A picture was not there yet when it was painted.
    pub missed: bool,
    /// Page units per point of the slide being painted.
    pub point: f32,
}

/// A JPEG read at the smallest of its fractions (an eighth to the whole) that is not smaller
/// than `w` by `h`: a photo on a thumbnail takes a tenth of the time and of the memory.
fn photo(bytes: &[u8], w: u32, h: u32) -> Option<image::DynamicImage> {
    if !bytes.starts_with(&[0xff, 0xd8]) {
        return None;
    }
    let mut d = jpeg_decoder::Decoder::new(bytes);
    d.scale(w.min(65_535) as u16, h.min(65_535) as u16).ok()?;
    let dots = d.decode().ok()?;
    let i = d.info()?;
    let (w, h) = (u32::from(i.width), u32::from(i.height));
    match i.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => image::RgbImage::from_raw(w, h, dots).map(Into::into),
        jpeg_decoder::PixelFormat::L8 => image::GrayImage::from_raw(w, h, dots).map(Into::into),
        // Those of a printer: the other reader knows their colors.
        _ => None,
    }
}

/// What is inside `crop` of a picture, `w` by `h` dots.
fn made(pic: &Picture, w: u32, h: u32, crop: [f32; 4]) -> Option<Pixmap> {
    // As large as all of it is now.
    let whole = |n: u32, a: f32, z: f32| (n as f32 / (1.0 - a.max(0.0) - z.max(0.0)).max(0.01)).clamp(1.0, 4096.0) as u32;
    let all = (whole(w, crop[0], crop[2]), whole(h, crop[1], crop[3]));
    let img = if pic.is_drawing() {
        foreign::drawn(pic, all.0, all.1)?
    } else {
        match photo(&pic.bytes, all.0, all.1) {
            Some(p) => p,
            None => image::load_from_memory(&pic.bytes).ok()?,
        }
    };
    let [l, t, r, b] = crop.map(|v| f64::from(v.clamp(0.0, 0.999)));
    let (iw, ih) = (f64::from(img.width()), f64::from(img.height()));
    let img = if l + t + r + b > 0.0 { img.crop_imm((iw * l) as u32, (ih * t) as u32, ((iw * (1.0 - l - r)) as u32).max(1), ((ih * (1.0 - t - b)) as u32).max(1)) } else { img };
    let (w, h) = (w.clamp(1, 4096), h.clamp(1, 4096));
    // Where what is left of it stands: all over, but for the empty room.
    let part = |n: u32, a: f32, z: f32| {
        let all = (1.0 - a - z).max(0.001);
        let (from, to) = ((-a).max(0.0) / all, 1.0 - (-z).max(0.0) / all);
        let x = ((from * n as f32).round() as u32).min(n - 1);
        (x, ((to * n as f32).round() as u32).clamp(x + 1, n) - x)
    };
    let ((x, pw), (y, ph)) = (part(w, crop[0], crop[2]), part(h, crop[1], crop[3]));
    let rgba = img.resize_exact(pw, ph, image::imageops::FilterType::Triangle).to_rgba8();
    let mut pm = Pixmap::new(w, h)?;
    for (row, line) in rgba.as_raw().chunks_exact(pw as usize * 4).enumerate() {
        let at = ((y as usize + row) * w as usize + x as usize) * 4;
        for (d, s) in pm.data_mut()[at..at + pw as usize * 4].chunks_exact_mut(4).zip(line.chunks_exact(4)) {
            let a = u16::from(s[3]);
            for i in 0..3 {
                d[i] = (u16::from(s[i]) * a / 255) as u8;
            }
            d[3] = s[3];
        }
    }
    Some(pm)
}

/// Which picture, its size in dots and what is cut off.
pub type Key = (String, u32, u32, [u32; 4]);

/// The pictures a window waits for.
#[derive(Default)]
pub struct Later {
    want: Vec<Key>,
    /// The one being made.
    busy: Option<Key>,
    /// Counts the decks: what comes for an earlier one is not wanted any more.
    deck: u64,
}

/// A picture to make, away from the window.
pub struct Job {
    key: Key,
    deck: u64,
}

impl Job {
    pub fn run(self, pictures: &Pictures) -> Made {
        let pm = pictures.get(&self.key.0).and_then(|p| made(p, self.key.1, self.key.2, self.key.3.map(f32::from_bits)));
        Made { job: self, pm }
    }
}

pub struct Made {
    job: Job,
    pm: Option<Pixmap>,
}

impl Stage {
    /// One whose pictures come later: see [`Stage::job`] and [`Stage::put`].
    pub fn patient() -> Stage {
        Stage { later: Some(Later::default()), ..Stage::default() }
    }

    /// Forgets the pictures (another deck).
    pub fn clear(&mut self) {
        let later = self.later.take().map(|l| Later { want: Vec::new(), busy: l.busy, deck: l.deck + 1 });
        *self = Stage { later, ..Stage::default() };
    }

    /// The next picture to make, one at a time: the largest first, that is the slide's own.
    pub fn job(&mut self) -> Option<Job> {
        let l = self.later.as_mut().filter(|l| l.busy.is_none())?;
        let i = (0..l.want.len()).max_by_key(|i| (u64::from(l.want[*i].1) * u64::from(l.want[*i].2), *i))?;
        let key = l.want.remove(i);
        l.busy = Some(key.clone());
        Some(Job { key, deck: l.deck })
    }

    /// Takes a picture made; whether it is for what is shown.
    pub fn put(&mut self, m: Made) -> bool {
        let Some(l) = &mut self.later else { return false };
        l.busy = None;
        if m.job.deck != l.deck {
            return false;
        }
        self.keep(m.job.key, m.pm);
        true
    }

    fn keep(&mut self, k: Key, pm: Option<Pixmap>) -> Option<Rc<Pixmap>> {
        let pm = pm.map(Rc::new);
        self.room(pm.as_ref().map_or(0, |p| p.data().len()));
        self.pictures.insert(k, (self.painting, pm.clone()));
        pm
    }

    /// Makes room, but not with what this painting or the one before used: it would be
    /// made again at once.
    fn room(&mut self, more: usize) {
        if self.bytes + more > KEPT {
            let old = self.painting.saturating_sub(1);
            self.grounds.retain(|_, g| g.0 >= old);
            self.pictures.retain(|_, p| p.0 >= old);
            self.bytes = self.grounds.values().map(|g| g.1.data().len()).chain(self.pictures.values().filter_map(|p| p.1.as_ref()).map(|p| p.data().len())).sum();
        }
        self.bytes += more;
    }

    fn ground(&mut self, cv: &mut Canvas, layout: &str, bg: Background, p: &Palette, theme: &str, r: R) {
        let (from, to, angle) = match bg {
            Background::Solid(c) => return fill_rect(cv, r.0, r.1, r.2, r.3, hex(p.get(c))),
            Background::Gradient { from, to, angle } => (hex(p.get(from)), hex(p.get(to)), angle),
        };
        // Drawn once per size, then copied: a gradient is slow on a small machine.
        let s = cv.scale();
        let (w, h) = ((r.2 * s).round() as u32, (r.3 * s).round() as u32);
        let k = (theme.to_string(), layout.to_string(), w, h);
        if !self.grounds.contains_key(&k) {
            let Some(mut pm) = Pixmap::new(w.max(1), h.max(1)) else { return };
            // CSS: the angle runs clockwise from up, the ends on the corners.
            let a = (angle as f32).to_radians();
            let (dx, dy) = (a.sin(), -a.cos());
            let half = ((w as f32 * dx).abs() + (h as f32 * dy).abs()) / 2.0;
            let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
            let stops = vec![GradientStop::new(0.0, from), GradientStop::new(1.0, to)];
            if let Some(sh) = LinearGradient::new(Point::from_xy(cx - dx * half, cy - dy * half), Point::from_xy(cx + dx * half, cy + dy * half), stops, SpreadMode::Pad, Transform::identity()) {
                let mut paint = canvas::paint(from);
                paint.shader = sh;
                if let Some(q) = Rect::from_xywh(0.0, 0.0, w as f32, h as f32) {
                    pm.fill_rect(q, &paint, Transform::identity(), None);
                }
            }
            self.room(pm.data().len());
            self.grounds.insert(k.clone(), (0, Rc::new(pm)));
        }
        if let Some((used, pm)) = self.grounds.get_mut(&k) {
            *used = self.painting;
            pages::blit_scaled(cv, pm.as_ref().as_ref(), r, r);
        }
    }

    /// The ground of another program's slide.
    pub fn sheet(&mut self, cv: &mut Canvas, fill: &Paint, pictures: &Pictures, r: R) {
        match fill {
            Paint::None => return fill_rect(cv, r.0, r.1, r.2, r.3, Color::WHITE),
            Paint::Solid(c) => {
                if c[3] < 255 {
                    fill_rect(cv, r.0, r.1, r.2, r.3, Color::WHITE);
                }
                return fill_rect(cv, r.0, r.1, r.2, r.3, foreign::paint::color(*c));
            }
            _ => {}
        }
        // Drawn once per size, as the layouts' own.
        let s = cv.scale();
        let (w, h) = ((r.2 * s).round().max(1.0) as u32, (r.3 * s).round().max(1.0) as u32);
        let k = (format!("{fill:?}"), String::new(), w, h);
        if !self.grounds.contains_key(&k) {
            let Some(mut pm) = Pixmap::new(w, h) else { return };
            pm.fill(Color::WHITE);
            let mut c = Canvas::new(pm.as_mut(), 0, 0, w, h);
            if let Some(p) = Rect::from_xywh(0.0, 0.0, w as f32, h as f32).map(PathBuilder::from_rect) {
                // Tiles are as large as the slide shows them.
                let (point, missed) = (self.point, std::mem::take(&mut self.missed));
                self.point *= w as f32 / 640.0;
                self.pour(&mut c, &p, fill, Shade::Normal, pictures, (w as f32, h as f32), Transform::identity());
                self.point = point;
                let not_yet = std::mem::replace(&mut self.missed, missed);
                self.missed |= not_yet;
                if not_yet {
                    // Not yet as it will be.
                    return pages::blit_scaled(cv, pm.as_ref(), r, r);
                }
            }
            self.room(pm.data().len());
            self.grounds.insert(k.clone(), (0, Rc::new(pm)));
        }
        if let Some((used, pm)) = self.grounds.get_mut(&k) {
            *used = self.painting;
            pages::blit_scaled(cv, pm.as_ref().as_ref(), r, r);
        }
    }

    /// A picture decoded at the size it is shown (`cover`: cut to it).
    fn picture(&mut self, id: &str, pic: &Picture, w: u32, h: u32, cover: bool) -> Option<Rc<Pixmap>> {
        let (l, t, r, b) = if cover { cover_crop(f64::from(w), f64::from(h), pic.width, pic.height) } else { (0.0, 0.0, 0.0, 0.0) };
        self.cut(id, pic, w, h, [l as f32, t as f32, r as f32, b as f32])
    }

    /// The part of a picture inside `crop` (from the left, top, right and bottom), `w` by
    /// `h` pixels. Below zero there is empty room around it.
    pub fn cut(&mut self, id: &str, pic: &Picture, w: u32, h: u32, crop: [f32; 4]) -> Option<Rc<Pixmap>> {
        let k = (id.to_string(), w, h, crop.map(f32::to_bits));
        if let Some((used, p)) = self.pictures.get_mut(&k) {
            *used = self.painting;
            return p.clone();
        }
        let Some(l) = &mut self.later else { return self.keep(k, made(pic, w, h, crop)) };
        // An icon is there sooner than a painting without it.
        if !pic.is_drawing() && u64::from(pic.width) * u64::from(pic.height) <= SMALL {
            return self.keep(k, made(pic, w, h, crop));
        }
        self.missed = true;
        if l.busy.as_ref() != Some(&k) && !l.want.contains(&k) {
            // What was scrolled past long ago is not waited for.
            if l.want.len() >= 16 {
                l.want.remove(0);
            }
            l.want.push(k);
        }
        // The same at another size, meanwhile.
        let near = |c: &[u32; 4]| c.iter().zip(crop).all(|(a, b)| (f32::from_bits(*a) - b).abs() < 0.02);
        self.pictures.iter().filter(|(q, p)| q.0 == id && near(&q.3) && p.1.is_some()).max_by_key(|(q, _)| q.1).and_then(|(_, p)| p.1.clone())
    }

    /// Paints slide `i` in `r`, which has the shape of the deck's page.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(&mut self, cv: &mut Canvas, text: &mut Text, st: &State, i: usize, pictures: &Pictures, r: R, show: &Show) {
        let Some(s) = st.slides.get(i).filter(|_| cv.visible(r.0, r.1, r.2, r.3)) else { return };
        self.painting += 1;
        if s.more.is_some() {
            return foreign::paint::slide(self, cv, text, st, i, pictures, r, show);
        }
        let theme = st.theme.as_str();
        let z = r.2 / PAGE_W as f32;
        let p = spec::palette(theme);
        let l = spec::layout(&s.base.layout);
        self.ground(cv, &s.base.layout, l.background, &p, theme, r);
        for (i, e) in s.elements.iter().enumerate().filter(|(_, e)| e.behind) {
            self.element(cv, text, e, i, &p, l.dark, pictures, r, z, show);
        }
        for q in &l.rules {
            if show.hints.is_some() || !field(s, q.with).trim().is_empty() {
                let (x, w) = model::side_box(&s.image_side, q.x, q.w, true);
                fill_rrect(cv, r.0 + x as f32 * z, r.1 + q.y as f32 * z, w as f32 * z, (q.h as f32 * z).max(1.0), q.radius as f32 * z, hex(p.get(q.color)));
            }
        }
        for t in &l.texts {
            let f = field_of(t, &s.image_side, &p);
            if show.without == Some(f.name) && t.literal.is_none() {
                continue;
            }
            let mut st = f.style;
            let owned = field(s, f.name);
            let body = match t.literal {
                Some(l) if t.with.is_none_or(|w| !field(s, w).trim().is_empty()) => l,
                Some(_) => continue,
                None => owned.as_str(),
            };
            let mut body = body;
            if body.is_empty() {
                let Some(h) = show.hints else { continue };
                body = h(f.name);
                st.color = fade(st.color, 0.4);
                st.bullets = None;
            }
            if let (Some(n), true) = (show.bullets, t.list) {
                // Later columns wait for the earlier ones.
                let before = if f.name == "columns.1" { s.base.columns.first().map_or(0, Vec::len) } else { 0 };
                let n = n.saturating_sub(before);
                let end = body.match_indices('\n').nth(n.max(1) - 1).map_or(body.len(), |(i, _)| i);
                body = if n == 0 { "" } else { &body[..end] };
                if body.is_empty() {
                    continue;
                }
            }
            let k = if f.shrink { s.base.fit as f32 } else { 1.0 };
            let lay = boxtext::at_scale(body, &st, f.r.2, f.r.3, k, &*text);
            boxtext::paint(cv, text, body, &lay, &st, r.0 + f.r.0 * z, r.1 + f.r.1 * z, z);
        }
        for (i, e) in s.elements.iter().enumerate().filter(|(_, e)| !e.behind) {
            self.element(cv, text, e, i, &p, l.dark, pictures, r, z, show);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn element(&mut self, cv: &mut Canvas, text: &mut Text, e: &Element, i: usize, p: &Palette, dark: bool, pictures: &Pictures, page: R, z: f32, show: &Show) {
        let b = rect(e);
        let r = (page.0 + b.0 * z, page.1 + b.1 * z, b.2 * z, b.3 * z);
        let color = |c: &str| model::resolve_color(c, p, dark).map(|c| hex(&c));
        let typing = show.without_text.filter(|t| t.0 == i).map(|t| t.1);
        match e.kind.as_str() {
            "image" => {
                let Some((id, pic)) = e.src.strip_prefix("media:").and_then(|id| Some((id, pictures.get(id)?))) else {
                    return fill_rect(cv, r.0, r.1, r.2, r.3, fade(Color::from_rgba8(128, 128, 128, 255), 0.25));
                };
                let cover = e.fit == "cover";
                let d = if cover { r } else { let q = contain_box(r.0.into(), r.1.into(), r.2.into(), r.3.into(), pic.width, pic.height); (q.0 as f32, q.1 as f32, q.2 as f32, q.3 as f32) };
                let s = cv.scale();
                if let Some(pm) = self.picture(id, pic, (d.2 * s).round().max(1.0) as u32, (d.3 * s).round().max(1.0) as u32, cover) {
                    pages::blit_scaled(cv, pm.as_ref().as_ref(), d, page);
                } else if self.missed {
                    fill_rect(cv, d.0, d.1, d.2, d.3, fade(Color::from_rgba8(128, 128, 128, 255), 0.25));
                }
            }
            "text" => {
                if let Some(c) = color(&e.fill) {
                    fill_rect(cv, r.0, r.1, r.2, r.3, c);
                }
                if typing.is_none() {
                    label(cv, text, e, p, dark, page, z);
                }
            }
            "table" => {
                let c = model::table_colors(p, dark);
                for (ri, row) in e.rows.iter().enumerate() {
                    let head = ri == 0 && e.header;
                    let fill = hex(if head { &c.head_fill } else if (ri + usize::from(!e.header)) % 2 == 0 { &c.band } else { &c.fill });
                    let st = cell_style(e, p, dark, head);
                    for (ci, s) in row.iter().enumerate() {
                        let q = cell(e, ri, ci);
                        let d = ((page.0 + q.0 * z).round(), (page.1 + q.1 * z).round(), (page.0 + (q.0 + q.2) * z).round(), (page.1 + (q.1 + q.3) * z).round());
                        fill_rect(cv, d.0, d.1, d.2 - d.0, d.3 - d.1, fill);
                        fill_rect(cv, d.0, d.3 - 1.0, d.2 - d.0, 1.0, hex(&c.line));
                        if typing != Some(Some((ri, ci))) {
                            let lay = boxtext::layout(s, &st, q.2 - 2.0 * PAD, q.3, &*text);
                            boxtext::paint(cv, text, s, &lay, &st, page.0 + (q.0 + PAD) * z, page.1 + q.1 * z, z);
                        }
                    }
                }
            }
            _ => {
                let (fill, stroke) = (color(&e.fill), color(&e.stroke));
                let w = (e.stroke_width as f32 * z).max(0.5);
                let pen = Stroke { width: w, line_cap: LineCap::Round, ..Stroke::default() };
                let path = match e.shape.as_str() {
                    "line" | "arrow" => {
                        let Some(c) = stroke else { return };
                        let (x1, y1) = (r.0 + r.2, r.1 + r.3);
                        let len = (r.2 * r.2 + r.3 * r.3).sqrt().max(0.01);
                        let (ux, uy) = (r.2 / len, r.3 / len);
                        let tip = if e.shape == "arrow" { (w * 3.5).max(7.0 * z).min(len) } else { 0.0 };
                        let mut b = PathBuilder::new();
                        b.move_to(r.0, r.1);
                        b.line_to(x1 - ux * tip * 0.8, y1 - uy * tip * 0.8);
                        if let Some(l) = b.finish() {
                            cv.stroke_path(&l, &canvas::paint(c), &pen, Transform::identity(), None);
                        }
                        if tip > 0.0 {
                            let mut b = PathBuilder::new();
                            let (bx, by, h) = (x1 - ux * tip, y1 - uy * tip, tip * 0.5);
                            b.move_to(x1, y1);
                            b.line_to(bx - uy * h, by + ux * h);
                            b.line_to(bx + uy * h, by - ux * h);
                            b.close();
                            if let Some(t) = b.finish() {
                                cv.fill_path(&t, &canvas::paint(c), FillRule::Winding, Transform::identity(), None);
                            }
                        }
                        return;
                    }
                    "ellipse" => Rect::from_xywh(r.0, r.1, r.2, r.3).and_then(PathBuilder::from_oval),
                    _ => Rect::from_xywh(r.0, r.1, r.2, r.3).map(PathBuilder::from_rect),
                };
                let Some(path) = path else { return };
                if let Some(c) = fill {
                    cv.fill_path(&path, &canvas::paint(c), FillRule::Winding, Transform::identity(), None);
                }
                if let Some(c) = stroke {
                    cv.stroke_path(&path, &canvas::paint(c), &pen, Transform::identity(), None);
                }
                if typing.is_none() {
                    label(cv, text, e, p, dark, page, z);
                }
            }
        }
    }
}

/// The box an object's text is laid out in, in page units.
pub fn label_box(e: &Element) -> R {
    let r = rect(e);
    (r.0 + PAD, r.1 + PAD, (r.2 - 2.0 * PAD).max(8.0), (r.3 - 2.0 * PAD).max(8.0))
}

fn label(cv: &mut Canvas, text: &mut Text, e: &Element, p: &Palette, dark: bool, page: R, z: f32) {
    if e.text.is_empty() {
        return;
    }
    let st = text_style(e, p, dark);
    let b = label_box(e);
    let lay = boxtext::layout(&e.text, &st, b.2, b.3, &*text);
    boxtext::paint(cv, text, &e.text, &lay, &st, page.0 + b.0 * z, page.1 + b.1 * z, z);
}

/// Two whole frames one over the other, for a transition: `t` from 0 to 1.
pub fn transition(cv: &mut Canvas, kind: &str, from: &Pixmap, to: &Pixmap, r: R, t: f32) {
    let shift = |cv: &mut Canvas, pm: &Pixmap, dx: f32, dy: f32| pages::blit_scaled(cv, pm.as_ref(), (r.0 + dx, r.1 + dy, r.2, r.3), r);
    match kind {
        "slide" => {
            shift(cv, from, 0.0, 0.0);
            shift(cv, to, r.2 * (1.0 - t), 0.0);
        }
        "push" => {
            shift(cv, from, -r.2 * t, 0.0);
            shift(cv, to, r.2 * (1.0 - t), 0.0);
        }
        "zoom" => {
            shift(cv, from, 0.0, 0.0);
            let k = 0.6 + 0.4 * t;
            pages::blit_scaled(cv, to.as_ref(), (r.0 + r.2 * (1.0 - k) / 2.0, r.1 + r.3 * (1.0 - k) / 2.0, r.2 * k, r.3 * k), r);
        }
        _ => {
            // A fade in whole numbers, straight into the pixels.
            shift(cv, from, 0.0, 0.0);
            let a = (t * 256.0) as u32;
            let (ox, oy) = cv.origin();
            let (w, h) = (cv.raw_width() as i32, cv.raw_height() as i32);
            let s = cv.scale();
            let (x0, y0) = ((r.0 * s).round() as i32 - ox, (r.1 * s).round() as i32 - oy);
            let (tw, th) = (to.width() as i32, to.height() as i32);
            let data = cv.data_mut();
            for y in y0.max(0)..(y0 + th).min(h) {
                let (from_x, to_x) = (x0.max(0), (x0 + tw).min(w));
                if to_x <= from_x {
                    break;
                }
                let src = &to.data()[((y - y0) * tw + from_x - x0) as usize * 4..][..(to_x - from_x) as usize * 4];
                let dst = &mut data[(y * w + from_x) as usize * 4..][..src.len()];
                for (d, s) in dst.iter_mut().zip(src) {
                    *d = ((u32::from(*d) * (256 - a) + u32::from(*s) * a) >> 8) as u8;
                }
            }
        }
    }
}

/// The colors an object may take by name, and how the theme shows them.
pub fn tokens(theme: &str, dark: bool) -> Vec<(&'static str, Color)> {
    let p = spec::palette(theme);
    ["accent", "ink", "body", "light", "darkA"].iter().filter_map(|t| Some((*t, hex(&model::resolve_color(t, &p, dark)?)))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deck(w: u32, h: u32) -> Pictures {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(w, h, image::Rgb([200, 10, 10])).write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        let p = Picture { bytes: bytes.into_inner(), mime: "image/png".into(), width: w, height: h };
        Pictures::from([("a".to_string(), p)])
    }

    #[test]
    fn a_window_does_not_wait_for_pictures() {
        let pics = deck(200, 100);
        let mut s = Stage::patient();
        assert!(s.cut("a", &pics["a"], 50, 25, [0.0; 4]).is_none() && s.missed);
        assert!(s.cut("a", &pics["a"], 100, 50, [0.0; 4]).is_none());
        // The larger one first, one at a time, and none twice.
        let j = s.job().unwrap();
        assert!(s.job().is_none());
        assert!(s.cut("a", &pics["a"], 100, 50, [0.0; 4]).is_none());
        assert!(s.put(j.run(&pics)));
        s.missed = false;
        assert_eq!(s.cut("a", &pics["a"], 100, 50, [0.0; 4]).unwrap().width(), 100);
        assert!(!s.missed);
        // The other size stands in until its own is there.
        assert_eq!(s.cut("a", &pics["a"], 50, 25, [0.0; 4]).unwrap().width(), 100);
        let j = s.job().unwrap();
        // Another deck: not wanted any more.
        s.clear();
        assert!(!s.put(j.run(&pics)) && s.job().is_none());
        // A small one is there at once, and so are all without a window.
        let small = deck(20, 10);
        assert!(s.cut("a", &small["a"], 20, 10, [0.0; 4]).is_some());
        assert!(Stage::default().cut("a", &pics["a"], 50, 25, [0.0; 4]).is_some());
    }

    #[test]
    fn a_photo_is_read_at_a_fraction() {
        let mut b = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_fn(640, 400, |x, _| image::Rgb(if x < 320 { [250, 0, 0] } else { [0, 0, 250] })).write_to(&mut b, image::ImageFormat::Jpeg).unwrap();
        let bytes = b.into_inner();
        let i = photo(&bytes, 70, 40).unwrap().to_rgb8();
        assert_eq!(i.dimensions(), (80, 50));
        assert!(i.get_pixel(5, 5)[0] > 200 && i.get_pixel(75, 45)[2] > 200);
        assert_eq!(photo(&bytes, 640, 400).unwrap().width(), 640);
        assert!(photo(b"\x89PNG", 1, 1).is_none());
    }

    #[test]
    fn what_is_in_use_stays() {
        let pics = deck(200, 100);
        let mut s = Stage::default();
        for n in 0..5 {
            s.painting = 10;
            s.cut("a", &pics["a"], 1500 + n, 1000, [0.0; 4]).unwrap();
        }
        assert_eq!(s.pictures.len(), 5, "all of one painting");
        s.painting = 20;
        s.cut("a", &pics["a"], 100, 50, [0.0; 4]).unwrap();
        assert_eq!((s.pictures.len(), s.bytes), (1, 100 * 50 * 4));
    }
}
