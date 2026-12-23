//! `lite-reader --widgets`: the "Reading" desktop widget (LiteAura's
//! `widget.js` and `widget.css`).
//!
//! One process draws every placed `reading` widget on its own bottom-layer
//! surface (`lite_core::widgets::Host`). Sizes:
//!
//! * 2x2: the cover with the round continue button beside it, the title (two
//!   lines), a meter with the percentage read;
//! * 4x2: the cover at full height, then "Reading", the title, the authors,
//!   and at the foot the meter with the percentage and the continue button.
//!
//! The book is the first of the library's "reading" list (started, not
//! finished, opened last first) whose file is still there. Its cover is
//! decoded once (a JPEG at a reduced DCT scale) and cut to the box at layout;
//! a book without one gets the library's coloured cover with its initials.
//! Continue, the cover or the title open the book in the window where it was
//! left; the empty state opens the library. Read again on `refresh` (the
//! window and the MCP tools send it), on `reload` (the layout changed) and
//! every five minutes; nothing runs in between.

use std::os::fd::BorrowedFd;
use std::path::Path;
use std::time::{Duration, Instant};

use image::{DynamicImage, GenericImageView};
use lite_core::widgets::{self as lw, Host, Item};
use lite_reader_core::book;
use lite_reader_core::store::{self, BookRow, ListQuery};
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::canvas::Canvas;
use lite_ui::icons::IconFn;
use lite_ui::tiny_skia::{Color, IntSize, Pixmap};
use lite_ui::widget::{self as wui, EmptyBox, Tone};
use lite_ui::{i18n, icon, inside, pages, theme, Text, Weight, R};

use crate::data::{self, USER};
use crate::APP;

/// LiteAura's `REFRESH_MS`.
const REFRESH: Duration = Duration::from_secs(300);
/// Covers are decoded no larger than this (the 4x2 box is about 100 x 146 px).
const COVER_MAX: u32 = 320;
/// Bigger pictures are not decoded at all.
const MAX_PIXELS: u64 = 40_000_000;
/// The cover's rounded corners.
const COVER_R: f32 = 5.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Continue,
    Library,
}

/// Where one card's parts go.
#[derive(Default)]
struct Lay {
    cover: Option<R>,
    /// The cover (or the placeholder) at its box's size.
    cover_pm: Option<Pixmap>,
    action: Option<(f32, f32)>,
    title: Option<R>,
    title_lines: Vec<String>,
    title_size: f32,
    /// x, baseline, width.
    authors: Option<(f32, f32, f32)>,
    meter: Option<R>,
    head: Option<R>,
    empty: Option<EmptyBox>,
}

struct Surf {
    id: Id,
    item: Item,
    w: f32,
    h: f32,
    lay: Lay,
    hits: Vec<(R, Hit)>,
    hover: Option<Hit>,
}

struct Widgets {
    host: Host,
    text: Text,
    book: Option<BookRow>,
    /// The book's cover, decoded: its id and file mtime, the picture.
    cover: Option<(String, i64, Option<DynamicImage>)>,
    surfs: Vec<Surf>,
    next_refresh: Instant,
}

fn doc_icon(cv: &mut Canvas, cx: f32, cy: f32, s: f32, c: Color) {
    icon::draw(cv, "ui/doc", cx, cy, s, c);
}

fn play_icon(cv: &mut Canvas, cx: f32, cy: f32, s: f32, c: Color) {
    icon::draw(cv, "ui/play", cx, cy, s, c);
}

/// The book being read: started, not finished, its file still there.
fn reading_book() -> Option<BookRow> {
    let db = data::open_db().ok()?;
    let q = ListQuery { filter: Some("reading".into()), ..Default::default() };
    store::list(&db, USER, &q).ok()?.into_iter().find(|b| Path::new(&b.path).exists())
}

/// A cover's bytes decoded, no larger than [`COVER_MAX`] on its long side.
fn decode(bytes: &[u8]) -> Option<DynamicImage> {
    let reader = image::io::Reader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    let format = reader.format()?;
    let (w, h) = image::io::Reader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?.into_dimensions().ok()?;
    if w == 0 || h == 0 || w as u64 * h as u64 > MAX_PIXELS {
        return None;
    }
    let img = if format == image::ImageFormat::Jpeg {
        let mut dec = image::codecs::jpeg::JpegDecoder::new(std::io::Cursor::new(bytes)).ok()?;
        dec.scale(COVER_MAX as u16, COVER_MAX as u16).ok()?;
        DynamicImage::from_decoder(dec).ok()?
    } else {
        reader.decode().ok()?
    };
    let (w, h) = img.dimensions();
    Some(if w.max(h) > COVER_MAX { img.thumbnail(COVER_MAX, COVER_MAX) } else { img })
}

fn cover_of(b: &BookRow) -> Option<DynamicImage> {
    if !b.has_cover {
        return None;
    }
    let loaded = book::load(Path::new(&b.path)).ok()?;
    let (_, bytes) = loaded.book.cover_bytes()?;
    decode(&bytes)
}

/// `img` cut to fill `w` x `h`, premultiplied, its corners rounded.
fn fill(img: &DynamicImage, w: u32, h: u32) -> Option<Pixmap> {
    let rgba = img.resize_to_fill(w.max(1), h.max(1), image::imageops::FilterType::Triangle).to_rgba8();
    let (pw, ph) = rgba.dimensions();
    let mut data = rgba.into_raw();
    for px in data.as_chunks_mut::<4>().0 {
        let a = px[3] as u32;
        if a < 255 {
            for c in &mut px[..3] {
                *c = ((*c as u32 * a + 127) / 255) as u8;
            }
        }
    }
    let mut pm = Pixmap::from_vec(data, IntSize::from_wh(pw, ph)?)?;
    lite_ui::canvas::round_corners(&mut pm, COVER_R);
    Some(pm)
}

/// The placeholder cover: LiteAura's `linear-gradient(160deg, hsl(hue 42%
/// 46%), hsl(hue + 35 48% 28%))`, corners rounded.
fn placeholder(hue: f32, w: u32, h: u32) -> Option<Pixmap> {
    let mut pm = Pixmap::new(w.max(1), h.max(1))?;
    let (a, b) = (hsl(hue, 0.42, 0.46), hsl(hue + 35.0, 0.48, 0.28));
    // 160deg points down and a little left: the gradient line's direction.
    let (dx, dy) = (-(20f32.to_radians().sin()), 20f32.to_radians().cos());
    let (fw, fh) = (pm.width() as f32, pm.height() as f32);
    let half = (fw * dx.abs() + fh * dy.abs()) / 2.0;
    let stride = pm.width() as usize * 4;
    let data = pm.data_mut();
    for y in 0..h.max(1) as usize {
        for x in 0..w.max(1) as usize {
            let p = (x as f32 + 0.5 - fw / 2.0) * dx + (y as f32 + 0.5 - fh / 2.0) * dy;
            let t = ((p / half.max(1.0)) * 0.5 + 0.5).clamp(0.0, 1.0);
            let mix = |u: f32, v: f32| ((u + (v - u) * t) * 255.0).round() as u8;
            let o = y * stride + x * 4;
            data[o..o + 4].copy_from_slice(&[mix(a.red(), b.red()), mix(a.green(), b.green()), mix(a.blue(), b.blue()), 255]);
        }
    }
    lite_ui::canvas::round_corners(&mut pm, COVER_R);
    Some(pm)
}

/// The placeholder's hue (LiteAura's `hueFor`).
pub fn hue_for(text: &str) -> u32 {
    text.chars().fold(0, |h, c| (h * 31 + c as u32) % 360)
}

/// The placeholder's letters (LiteAura's `initials`): the first letters of
/// the first two words, punctuation dropped, upper-cased.
pub fn initials(title: &str) -> String {
    let clean: String = title.chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    let out: String = clean.split_whitespace().take(2).filter_map(|w| w.chars().next()).flat_map(char::to_uppercase).collect();
    if out.is_empty() {
        "?".into()
    } else {
        out
    }
}

/// An HSL color (degrees, 0..1, 0..1).
pub fn hsl(h: f32, s: f32, l: f32) -> Color {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = h.rem_euclid(360.0) / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    Color::from_rgba(r + m, g + m, b + m, 1.0).unwrap_or(Color::BLACK)
}

fn title_of(b: &BookRow) -> String {
    if b.title.trim().is_empty() {
        b.file_name()
    } else {
        b.title.clone()
    }
}

fn percent(p: f64) -> String {
    let p = if p.is_finite() { p.clamp(0.0, 1.0) } else { 0.0 };
    format!("{}%", (p * 100.0).round() as u32)
}

impl Widgets {
    fn load(&mut self) {
        self.book = reading_book();
        self.cover = match &self.book {
            Some(b) => match self.cover.take() {
                Some(c) if c.0 == b.id && c.1 == b.mtime => Some(c),
                _ => Some((b.id.clone(), b.mtime, cover_of(b))),
            },
            None => None,
        };
    }

    fn layout_all(&mut self, cx: &mut Cx<Self>) {
        for i in 0..self.surfs.len() {
            self.layout(i);
            cx.mark(self.surfs[i].id);
        }
    }

    /// `title` in at most `lines` lines of `w` px, the last one cut.
    fn title_lines(&self, title: &str, size: f32, w: f32, lines: usize) -> Vec<String> {
        let mut ranges = Vec::new();
        self.text.wrap(title, size, Weight::Medium, w, &mut ranges);
        let mut out: Vec<String> = ranges.iter().take(lines).map(|&(a, b)| title[a..b].trim().to_string()).collect();
        if ranges.len() > lines {
            let rest = title[ranges[lines - 1].0..].trim().to_string();
            if let Some(last) = out.last_mut() {
                *last = self.text.fit(&rest, size, Weight::Medium, w);
            }
        }
        out
    }

    fn layout(&mut self, i: usize) {
        let (w, h, wide) = (self.surfs[i].w, self.surfs[i].h, self.surfs[i].item.w >= 4);
        let mut lay = Lay::default();
        let mut hits = Vec::new();
        if w > 0.0 {
            let f = lw::FRAME as f32;
            let b = wui::body((f, f, w - 2.0 * f, h - 2.0 * f));
            match self.book.clone() {
                None => {
                    lay.head = Some(b);
                    let top = b.1 + wui::HEAD_H + wui::GAP;
                    let area = (b.0, top, b.2, (b.1 + b.3 - top).max(0.0));
                    let e = wui::empty_layout(&self.text, area, Some(i18n::t("plugin.reader.widget.openLibrary")));
                    hits.push((area, Hit::Library));
                    lay.empty = Some(e);
                }
                Some(book) => self.layout_book(&book, b, wide, &mut lay, &mut hits),
            }
        }
        let s = &mut self.surfs[i];
        s.lay = lay;
        s.hits = hits;
    }

    fn layout_book(&self, book: &BookRow, b: R, wide: bool, lay: &mut Lay, hits: &mut Vec<(R, Hit)>) {
        let title = title_of(book);
        let half = wui::ACTION / 2.0;
        if wide {
            // The cover at full height, the text beside it.
            let cw = (b.3 * 2.0 / 3.0).round().min(b.2 * 0.4);
            lay.cover = Some((b.0, b.1, cw, b.3));
            let x = b.0 + cw + 14.0;
            let sw = (b.0 + b.2 - x).max(10.0);
            lay.head = Some((x, b.1, sw, b.3));
            let y = b.1 + wui::HEAD_H + 7.0;
            lay.title_size = 15.5;
            lay.title_lines = self.title_lines(&title, lay.title_size, sw, 2);
            let th = lay.title_lines.len().max(1) as f32 * (lay.title_size * 1.25).round();
            lay.title = Some((x, y, sw, th));
            if !book.authors.is_empty() {
                lay.authors = Some((x, (y + th + 5.0 + 12.5).round(), sw));
            }
            let ay = b.1 + b.3 - half;
            lay.action = Some((b.0 + b.2 - half, ay));
            lay.meter = Some((x, ay - 2.0, (sw - wui::ACTION - 12.0 - 44.0).max(10.0), 4.0));
        } else {
            // Cover and button on top, title and progress below.
            // The cover takes what the title (one or two lines) leaves.
            let lh = (14.0f32 * 1.25).round();
            lay.title_size = 14.0;
            lay.title_lines = self.title_lines(&title, lay.title_size, b.2, 2);
            let th = lay.title_lines.len().max(1) as f32 * lh;
            let top_h = (b.3 - (7.0 + th + 7.0 + 14.0)).max(30.0);
            let cw = (top_h * 2.0 / 3.0).round().min(b.2 * 0.6).min(b.2 - wui::ACTION - 10.0).max(10.0);
            lay.cover = Some((b.0, b.1, cw, top_h));
            lay.action = Some((b.0 + b.2 - half, b.1 + top_h - half));
            let y = b.1 + top_h + 7.0;
            lay.title = Some((b.0, y, b.2, th));
            lay.meter = Some((b.0, y + th + 12.0, (b.2 - 44.0).max(10.0), 4.0));
        }
        for r in [lay.cover, lay.title].into_iter().flatten() {
            hits.push((r, Hit::Continue));
        }
        if let Some((ax, ay)) = lay.action {
            hits.push(((ax - half, ay - half, wui::ACTION, wui::ACTION), Hit::Continue));
        }
        if let Some(r) = lay.cover {
            let (cw, ch) = (r.2.round() as u32, r.3.round() as u32);
            lay.cover_pm = match self.cover.as_ref().and_then(|c| c.2.as_ref()) {
                Some(img) => fill(img, cw, ch),
                None => placeholder(hue_for(&title) as f32, cw, ch),
            };
        }
    }

    fn hit_at(&self, i: usize, x: f32, y: f32) -> Option<Hit> {
        self.surfs[i].hits.iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }

    fn set_hover(&mut self, cx: &mut Cx<Self>, i: usize, h: Option<Hit>) {
        let s = &mut self.surfs[i];
        if s.hover != h {
            s.hover = h;
            cx.mark(s.id);
        }
    }

    fn sync(&mut self, cx: &mut Cx<Self>) {
        let fresh = self.host.sync(cx, APP);
        if self.host.shown.is_empty() {
            cx.quit();
            return;
        }
        self.surfs.retain(|s| self.host.item(s.id).is_some());
        for (id, item) in &self.host.shown {
            match self.surfs.iter_mut().find(|s| s.id == *id) {
                Some(s) => s.item = item.clone(),
                None => self.surfs.push(Surf { id: *id, item: item.clone(), w: 0.0, h: 0.0, lay: Lay::default(), hits: Vec::new(), hover: None }),
            }
        }
        for id in fresh {
            if let Some(i) = self.surfs.iter().position(|s| s.id == id) {
                self.layout(i);
                cx.mark(id);
            }
        }
    }

    fn paint_surf(&mut self, i: usize, cv: &mut Canvas) {
        cv.fill(Color::TRANSPARENT);
        let (w, h) = (self.surfs[i].w, self.surfs[i].h);
        lw::paint_card(cv, w, h);
        let hover = self.surfs[i].hover;
        let wide = self.surfs[i].item.w >= 4;
        let label = String::from(i18n::t("plugin.reader.widget.reading.name"));
        let lay = std::mem::take(&mut self.surfs[i].lay);
        if let Some(e) = &lay.empty {
            if let Some(hr) = lay.head {
                wui::head(cv, &mut self.text, hr, Some(doc_icon as IconFn), &label, "", false);
            }
            let open = i18n::t("plugin.reader.widget.openLibrary");
            wui::empty(cv, &mut self.text, e, doc_icon, i18n::t("plugin.reader.widget.empty"), Some(open), hover == Some(Hit::Library));
        } else if let Some(book) = self.book.clone() {
            self.paint_book(cv, &book, &lay, wide, &label, hover == Some(Hit::Continue));
        }
        self.surfs[i].lay = lay;
    }

    fn paint_book(&mut self, cv: &mut Canvas, book: &BookRow, lay: &Lay, wide: bool, label: &str, on: bool) {
        let th = theme::current();
        let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
        if let (Some(r), Some(pm)) = (lay.cover, lay.cover_pm.as_ref()) {
            // LiteAura lifts the cover 2 px on hover.
            let y = if on { r.1 - 2.0 } else { r.1 };
            if th.flag("style.shadows") {
                lite_ui::canvas::shadow(cv, r.0, y, r.2, r.3, COVER_R, 4, 0.08, 4.0);
            }
            pages::blit(cv, pm.as_ref(), r.0, y, (r.0, y, r.2, r.3));
            if !book.has_cover || self.cover.as_ref().is_none_or(|c| c.2.is_none()) {
                let size = (r.3 * 0.09).clamp(16.0, 28.0);
                let white = Color::from_rgba8(255, 255, 255, 235);
                self.text.draw_fit(cv, &initials(&title_of(book)), r.0 + 8.0, (y + 8.0 + size).round(), size, Weight::Medium, white, r.2 - 16.0);
            }
        }
        if wide {
            if let Some(hr) = lay.head {
                wui::head(cv, &mut self.text, hr, Some(doc_icon as IconFn), label, "", false);
            }
        }
        if let Some(tr) = lay.title {
            let lh = (lay.title_size * 1.25).round();
            for (k, line) in lay.title_lines.iter().enumerate() {
                let base = (tr.1 + lh * k as f32 + lay.title_size).round();
                self.text.draw_fit(cv, line, tr.0, base, lay.title_size, Weight::Medium, fg, tr.2);
            }
        }
        if let Some((x, y, aw)) = lay.authors {
            self.text.draw_fit(cv, &book.authors.join(", "), x, y, 12.5, Weight::Regular, muted, aw);
        }
        if let Some(m) = lay.meter {
            wui::meter(cv, m, book.progress as f32);
            self.text.draw(cv, &percent(book.progress), m.0 + m.2 + 8.0, (m.1 + 6.5).round(), 12.0, Weight::Medium, muted);
        }
        if let Some((ax, ay)) = lay.action {
            wui::action(cv, ax, ay, play_icon, Tone::Accent, on);
        }
    }
}

impl App for Widgets {
    fn paint(&mut self, id: Id, cv: &mut Canvas) {
        if let Some(i) = self.surfs.iter().position(|s| s.id == id) {
            self.paint_surf(i, cv);
        }
    }

    fn configured(&mut self, _cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {
        let Some(i) = self.surfs.iter().position(|s| s.id == id) else { return };
        let s = &mut self.surfs[i];
        if (s.w, s.h) == (w as f32, h as f32) {
            return;
        }
        s.w = w as f32;
        s.h = h as f32;
        self.layout(i);
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        let Some(i) = self.surfs.iter().position(|s| s.id == id) else { return };
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                let h = self.hit_at(i, x, y);
                self.set_hover(cx, i, h);
            }
            Pointer::Leave => self.set_hover(cx, i, None),
            Pointer::Release { button: BTN_LEFT, x, y } => match self.hit_at(i, x, y) {
                Some(Hit::Continue) => {
                    if let Some(b) = &self.book {
                        lw::open_app(APP, Some(&data::msg::open(&b.id, None)));
                    }
                }
                Some(Hit::Library) => lw::open_app(APP, Some("show")),
                None => {}
            },
            _ => {}
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        match msg {
            "reload" => {
                self.sync(cx);
                self.load();
                self.layout_all(cx);
            }
            "refresh" => {
                self.load();
                self.layout_all(cx);
            }
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let now = Instant::now();
        if now >= self.next_refresh {
            self.next_refresh = now + REFRESH;
            self.load();
            self.layout_all(cx);
        }
    }

    fn wake_in(&self) -> Option<Duration> {
        Some(self.next_refresh.saturating_duration_since(Instant::now()) + Duration::from_millis(5))
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        Vec::new()
    }

    fn theme_changed(&mut self, cx: &mut Cx<Self>) {
        self.layout_all(cx);
    }
}

pub fn run() {
    if app::send(&lw::bus_name(APP), "reload") {
        return;
    }
    app::run(&lw::bus_name(APP), move |cx: &mut Cx<Widgets>| {
        let mut w = Widgets { host: Host::default(), text: Text::new(), book: None, cover: None, surfs: Vec::new(), next_refresh: Instant::now() + REFRESH };
        w.load();
        w.sync(cx);
        w
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_follow_liteaura() {
        // hueFor("Dune") step by step: 68, 117 + 68 * 31, ...
        let mut h = 0u32;
        for c in "Dune".chars() {
            h = (h * 31 + c as u32) % 360;
        }
        assert_eq!(hue_for("Dune"), h);
        assert_eq!(hue_for(""), 0);
        assert_eq!(initials("the left hand of darkness"), "TL");
        assert_eq!(initials("Dune"), "D");
        assert_eq!(initials("«Ëmma», a novel"), "ËA");
        assert_eq!(initials("…"), "?");
        let red = hsl(0.0, 1.0, 0.5);
        assert!((red.red() - 1.0).abs() < 1e-3 && red.green() < 1e-3 && red.blue() < 1e-3);
        let pm = placeholder(210.0, 60, 90).unwrap();
        let top = pm.pixel(30, 2).unwrap();
        let bottom = pm.pixel(30, 87).unwrap();
        assert!(top.red() as u32 + top.green() as u32 + top.blue() as u32 > bottom.red() as u32 + bottom.green() as u32 + bottom.blue() as u32);
        assert_eq!(pm.pixel(0, 0).unwrap().alpha(), 0, "corners are rounded");
    }

    #[test]
    fn covers_are_decoded_small_and_cut_to_their_box() {
        let img = image::RgbaImage::from_pixel(600, 900, image::Rgba([200, 10, 10, 255]));
        let mut png = Vec::new();
        DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageOutputFormat::Png).unwrap();
        let d = decode(&png).unwrap();
        assert_eq!(d.dimensions(), (213, 320));
        let pm = fill(&d, 80, 120).unwrap();
        assert_eq!((pm.width(), pm.height()), (80, 120));
        assert!(decode(b"nope").is_none());
        assert_eq!(percent(0.426), "43%");
        assert_eq!(percent(f64::NAN), "0%");
    }
}
