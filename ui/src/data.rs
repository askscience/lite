//! Data display: chips (choices that can be on, quick actions) with the flow
//! layout that wraps them, list rows (the hover of a row, navigation rows of a
//! sidebar with a count badge), avatars (a round photo, or initials on a color
//! taken from the name) and key/value rows. LiteAura: `data.js` (`chip`, `list`,
//! `listItem`, `avatar`, `keyValue`).
//!
//! ```ignore
//! let widths = labels.iter().map(|l| data::chip_width(&text, l, false, false));
//! let bottom = data::flow(widths, x, y, max_w, data::CHIP_H, 6.0, &mut rects); // at layout
//! data::chip(cv, &mut text, rects[i], labels[i], None, i == chosen, hover, None);
//! data::row_hover(cv, r, hover);
//! let fg = data::nav_row(cv, &mut text, r, "Today", "3", Tone::Neutral, active, hover);
//! my_icon(cv, r.0 + data::NAV_ICON_X, r.1 + r.3 / 2.0, 16.0, fg);
//! let photo = data::avatar_photo(&rgba, w, h, 36);                 // once, kept
//! data::avatar(cv, &mut text, cx, cy, 36.0, name, &data::initials(name), photo.as_ref());
//! ```

use resvg::tiny_skia::{Color, FillRule, FilterQuality, IntSize, Paint, PathBuilder, Pattern, Pixmap, PixmapPaint, SpreadMode, Transform};

use crate::access::{self, Info, Role};
use crate::canvas::{fill_circle, fill_rect, fill_rrect, Canvas};
use crate::feedback::{badge, Tone};
use crate::geom::R;
use crate::icons::{self, IconFn};
use crate::text::{self, Metrics, Text, Weight};
use crate::theme;
use crate::widgets;

/// Chip height.
pub const CHIP_H: f32 = 30.0;
const SIZE: f32 = 13.0;
const ICON: f32 = 14.0;
const CLOSE: f32 = 24.0;

/// The width a [`chip`] with `label` needs (with an icon, with a remove cross).
pub fn chip_width(text: &Text, label: &str, icon: bool, close: bool) -> f32 {
    let mut w = text.width(label, SIZE, Weight::Medium) + 28.0;
    if icon {
        w += ICON + 5.0;
    }
    if close {
        w += CLOSE - 6.0;
    }
    w.ceil()
}

/// The hit area of the remove cross of a chip in `r` drawn with one.
pub fn chip_close_rect(r: R) -> R {
    (r.0 + r.2 - CLOSE - 3.0, r.1 + (r.3 - CLOSE) / 2.0, CLOSE, CLOSE)
}

/// Paints a chip in `r`: a soft pill, filled with the accent (`control.chip_active`) when
/// `active`;
/// `close_hover`, when given, draws the remove cross with that hover (0 to 1).
#[allow(clippy::too_many_arguments)]
pub fn chip(cv: &mut Canvas, text: &mut Text, r: R, label: &str, icon: Option<IconFn>, active: bool, hover: f32, close_hover: Option<f32>) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    access::add(cv, r, || Info::button(label).on(active));
    let th = theme::current();
    let radius = th.pill(r.3);
    let (bg, fg) = if active { (th.color("control.chip_active"), th.color("control.chip_text")) } else { (th.color("control.chip"), th.color("palette.text")) };
    fill_rrect(cv, r.0, r.1, r.2, r.3, radius, bg);
    let down = crate::motion::pressed(cv, r, hover);
    widgets::highlight(cv, r, radius, 0.08, hover);
    widgets::highlight(cv, r, radius, 0.10, down);
    let cy = r.1 + r.3 / 2.0;
    let mut x = r.0 + 14.0;
    if let Some(draw) = icon {
        draw(cv, x + ICON / 2.0, cy, ICON, fg);
        x += ICON + 5.0;
    } else if close_hover.is_none() {
        // Centered, for a chip wider (or a little narrower) than its label asks.
        x = r.0 + ((r.2 - text.width(label, SIZE, Weight::Medium)) / 2.0).max(4.0);
    }
    text.draw(cv, label, x.round(), (cy + SIZE * 0.36).round(), SIZE, Weight::Medium, fg);
    if let Some(h) = close_hover {
        let c = chip_close_rect(r);
        widgets::icon_button(cv, c.0 + c.2 / 2.0, cy, c.2, h);
        icons::close(cv, c.0 + c.2 / 2.0, cy, 16.0, if active { fg } else { th.color("palette.muted") });
    }
}

/// Places items of `widths` left to right from (x, y), wrapping inside `max_w`,
/// rows `h` high and `gap` apart. Writes each rectangle to `out` (cleared first,
/// its buffer kept) and returns the bottom of the last row (`y` when empty).
pub fn flow(widths: impl IntoIterator<Item = f32>, x: f32, y: f32, max_w: f32, h: f32, gap: f32, out: &mut Vec<R>) -> f32 {
    out.clear();
    let (mut cx, mut cy) = (x, y);
    for w in widths {
        let w = w.min(max_w);
        if cx > x && cx + w > x + max_w {
            cx = x;
            cy += h + gap;
        }
        out.push((cx, cy, w, h));
        cx += w + gap;
    }
    if out.is_empty() {
        y
    } else {
        cy + h
    }
}

/// Places items of `widths` on one line inside `max_w`; those that do not fit
/// are left out and leave `more_w` for a "+N" chip, whose rectangle is the last
/// one then. Returns how many are left out.
#[allow(clippy::too_many_arguments)]
pub fn one_line(widths: &[f32], more_w: f32, x: f32, y: f32, max_w: f32, h: f32, gap: f32, out: &mut Vec<R>) -> usize {
    out.clear();
    let all: f32 = widths.iter().sum::<f32>() + gap * widths.len().saturating_sub(1) as f32;
    let room = if all <= max_w { max_w } else { max_w - more_w - gap };
    let mut cx = x;
    for w in widths {
        if cx + w > x + room + 0.01 {
            break;
        }
        out.push((cx, y, *w, h));
        cx += w + gap;
    }
    let left = widths.len() - out.len();
    if left > 0 {
        out.push((cx, y, more_w, h));
    }
    left
}

/// The corners of a row.
pub fn row_radius() -> f32 {
    theme::current().num("style.control_radius")
}

/// The hover layer of a row.
pub fn row_hover(cv: &mut Canvas, r: R, hover: f32) {
    access::add(cv, r, || Info::new(Role::Row, ""));
    crate::motion::row(cv, r);
    soft_hover(cv, r, row_radius(), hover);
}

/// The soft fill of a row under the pointer.
fn soft_hover(cv: &mut Canvas, r: R, radius: f32, hover: f32) {
    if hover > 0.004 {
        fill_rrect(cv, r.0, r.1, r.2, r.3, radius, crate::color::fade(theme::current().color("palette.soft"), hover.min(1.0)));
    }
}

/// The ground of a list row: the selection, or the hover.
pub fn row_ground(cv: &mut Canvas, r: R, selected: bool, hover: f32) {
    access::add(cv, r, || Info::new(Role::Row, "").on(selected));
    if selected {
        crate::motion::row(cv, r);
        fill_rrect(cv, r.0, r.1, r.2, r.3, row_radius(), selected_fill());
    } else {
        row_hover(cv, r, hover);
    }
}

/// The background of a selected row (`control.row_selected`).
pub fn selected_fill() -> Color {
    theme::current().color("control.row_selected")
}

/// The label's size in a [`nav_row`].
pub const NAV_TEXT: f32 = 14.0;
/// Where the icon's center sits in a [`nav_row`], from the row's left edge.
pub const NAV_ICON_X: f32 = 22.0;
/// Where the label of a [`nav_row`] starts, from the row's left edge.
pub const NAV_LABEL_X: f32 = 46.0;

/// The ground of a navigation entry: the selection, or the hover ([`nav_row`]
/// draws it with the label).
pub fn nav_ground(cv: &mut Canvas, r: R, active: bool, hover: f32) {
    access::add(cv, r, || Info::new(Role::Row, "").on(active));
    let radius = theme::current().num("style.control_radius").min(r.3 / 2.0);
    if active {
        crate::motion::chosen(cv, r);
        fill_rrect(cv, r.0, r.1, r.2, r.3, radius, selected_fill());
    } else {
        soft_hover(cv, r, radius, hover);
    }
}

/// Size of the icon of a [`nav_icon`].
pub const NAV_ICON: f32 = 20.0;

/// A [`nav_row`] of a sidebar folded to its icons: the ground in `r`. Returns the
/// ink of the icon the caller draws in the middle, [`NAV_ICON`] px.
pub fn nav_icon(cv: &mut Canvas, r: R, active: bool, hover: f32) -> Color {
    nav_ground(cv, r, active, hover);
    if active {
        theme::current().accent_ink()
    } else {
        theme::current().color("palette.text")
    }
}

/// A navigation row in `r`: the selection or hover background, then `label`
/// (already fitted to the room), in the accent when `active`, and `badge` at the right
/// (none when empty). Returns the color of the icon the caller draws at
/// [`NAV_ICON_X`].
#[allow(clippy::too_many_arguments)]
pub fn nav_row(cv: &mut Canvas, text: &mut Text, r: R, label: &str, badge_text: &str, tone: Tone, active: bool, hover: f32) -> Color {
    let th = theme::current();
    nav_ground(cv, r, active, hover);
    let ink = th.color("palette.text");
    let fg = if active { th.accent_ink() } else { ink };
    let cy = r.1 + r.3 / 2.0;
    text.draw(cv, label, r.0 + NAV_LABEL_X, (cy + NAV_TEXT * 0.36).round(), NAV_TEXT, Weight::Medium, fg);
    if !badge_text.is_empty() {
        badge(cv, text, r.0 + r.2 - 8.0, cy, badge_text, tone);
    }
    ink
}

// ---------- Avatar (LiteAura: avatar) ----------

/// Two letters for a face without a photo: the first letters of the first and
/// last words ("Ada King Lovelace" -> "AL"), one for a single word, "?" for none.
pub fn initials(name: &str) -> String {
    let mut words = name.split_whitespace();
    let first = words.next().and_then(|w| w.chars().next());
    let last = words.last().and_then(|w| w.chars().next());
    let mut out = String::new();
    for c in first.into_iter().chain(last) {
        out.extend(c.to_uppercase());
    }
    if out.is_empty() {
        out.push('?');
    }
    out
}

/// A stable number for `name` (FNV-1a), the same on every run and machine.
fn name_hash(name: &str) -> u32 {
    name.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193))
}

/// The disc behind an avatar's initials: a hue taken from `name`, with the
/// theme's saturation and brightness (`control.avatar_saturation`,
/// `control.avatar_brightness`), so a person keeps one color everywhere.
pub fn avatar_color(name: &str) -> Color {
    let th = theme::current();
    let hue = (name_hash(name) % 360) as f32;
    crate::color::from_hsv(hue, th.num("control.avatar_saturation"), th.num("control.avatar_brightness"), 1.0)
}

/// A round photo for [`avatar`]: the centered square of an image (straight,
/// not premultiplied, RGBA rows `w` pixels wide) scaled to a disc `d` pixels
/// across, with soft edges. Made once per size and kept by the caller, so a
/// repaint only blends pixels. `None` when the data does not match `w`×`h`.
pub fn avatar_photo(rgba: &[u8], w: u32, h: u32, d: u32) -> Option<Pixmap> {
    if w == 0 || h == 0 || d == 0 || rgba.len() != (w as usize) * (h as usize) * 4 {
        return None;
    }
    let mut data = rgba.to_vec();
    for px in data.as_chunks_mut::<4>().0 {
        let a = px[3] as u16;
        if a < 255 {
            for c in &mut px[..3] {
                *c = ((*c as u16 * a + 127) / 255) as u8;
            }
        }
    }
    let src = Pixmap::from_vec(data, IntSize::from_wh(w, h)?)?;
    let mut out = Pixmap::new(d, d)?;
    let side = w.min(h) as f32;
    let k = d as f32 / side;
    let (sx, sy) = ((w as f32 - side) / 2.0, (h as f32 - side) / 2.0);
    let t = Transform::from_row(k, 0.0, 0.0, k, -sx * k, -sy * k);
    let paint = Paint { anti_alias: true, shader: Pattern::new(src.as_ref(), SpreadMode::Pad, FilterQuality::Bicubic, 1.0, t), ..Paint::default() };
    let r = d as f32 / 2.0;
    let circle = PathBuilder::from_circle(r, r, r)?;
    out.fill_path(&circle, &paint, FillRule::Winding, Transform::identity(), None);
    Some(out)
}

/// Paints an avatar of diameter `d` centered on (`cx`, `cy`): the `photo` made
/// by [`avatar_photo`] for this size, else `letters` (see [`initials`]) on the
/// color of `name` ([`avatar_color`]) in `control.avatar_text`. LiteAura:
/// `avatar` (a round face; the size given in pixels).
#[allow(clippy::too_many_arguments)]
pub fn avatar(cv: &mut Canvas, text: &mut Text, cx: f32, cy: f32, d: f32, name: &str, letters: &str, photo: Option<&Pixmap>) {
    let (x, y) = ((cx - d / 2.0).round(), (cy - d / 2.0).round());
    if !cv.visible(x, y, d, d) {
        return;
    }
    if let Some(p) = photo {
        let (pw, ph) = (p.width(), p.height());
        if (pw as f32 - d).abs() < 1.0 {
            crate::canvas::blend_pixmap_px(cv, p.as_ref(), 0, 0, pw, ph, x as i32, y as i32);
        } else {
            let k = d / pw as f32;
            let paint = PixmapPaint { quality: FilterQuality::Bilinear, ..PixmapPaint::default() };
            cv.draw_pixmap(0, 0, p.as_ref(), &paint, Transform::from_row(k, 0.0, 0.0, k, x, y), None);
        }
        return;
    }
    fill_circle(cv, x + d / 2.0, y + d / 2.0, d / 2.0, avatar_color(name));
    let size = (d * 0.36).max(9.0);
    let fg = theme::current().color("control.avatar_text");
    let w = text.width(letters, size, Weight::Medium);
    text.draw(cv, letters, (x + (d - w) / 2.0).round(), (y + d / 2.0 + size * 0.36).round(), size, Weight::Medium, fg);
}

// ---------- Key and value rows (LiteAura: keyValue) ----------

/// Height of a one-line row of a [`KeyValue`] list.
pub const KV_ROW_H: f32 = 40.0;
const KV_KEY: f32 = 11.0;
const KV_VALUE: f32 = 13.5;
const KV_LINE: f32 = 20.0;
/// The key column never gets narrower than this (LiteAura: 64 px).
const KV_KEY_MIN: f32 = 64.0;
const KV_GAP: f32 = 12.0;

/// One laid-out row of a [`KeyValue`] list.
#[derive(Clone, Debug, Default)]
pub struct KvRow {
    /// The key as shown (in capitals).
    pub key: String,
    pub value: String,
    /// The value's wrapped lines, as byte ranges of `value`.
    lines: Vec<(usize, usize)>,
    /// Top of the row, from the top of the list.
    pub y: f32,
    pub h: f32,
}

/// Label and value rows with hairlines between them (LiteAura: `keyValue`, and
/// the label-led `hairlineRow`): each key in small muted capitals in a column at
/// the left, its value beside it, wrapped and keeping its line breaks, and room
/// at the right for a trailing control the caller draws (a copy button, say).
///
/// ```ignore
/// let h = kv.layout(&text, [("mobile", "+39 333 1234567"), ("work", "0471 123456")], w, 36.0);
/// kv.paint(cv, &mut text, x, y, w, |i| fx.get(Hit::Row(i)), |_| fg);
/// let r = kv.row_rect(i, x, y, w);       // its hit area; the trail is at the right
/// ```
#[derive(Clone, Debug, Default)]
pub struct KeyValue {
    pub rows: Vec<KvRow>,
    /// Width of the key column (0 when no row has a key).
    pub key_w: f32,
    /// Room kept at the right of each row.
    pub trail: f32,
    /// Height of the whole list.
    pub height: f32,
}

impl KeyValue {
    /// Lays out `rows` (key, value) for a list `w` wide, keeping `trail` px at
    /// the right of each row. Row buffers are reused. Returns the height.
    pub fn layout<'a>(&mut self, m: &impl Metrics, rows: impl IntoIterator<Item = (&'a str, &'a str)>, w: f32, trail: f32) -> f32 {
        let mut n = 0;
        for (key, value) in rows {
            if n == self.rows.len() {
                self.rows.push(KvRow::default());
            }
            let row = &mut self.rows[n];
            row.key.clear();
            row.key.extend(key.chars().flat_map(char::to_uppercase));
            row.value.clear();
            row.value.push_str(value);
            n += 1;
        }
        self.rows.truncate(n);
        let widest = self.rows.iter().map(|r| m.width(&r.key, KV_KEY, Weight::Mono)).fold(0.0, f32::max);
        self.key_w = if widest > 0.0 { (widest + KV_GAP).max(KV_KEY_MIN).min((w * 0.4).max(KV_KEY_MIN)).ceil() } else { 0.0 };
        self.trail = trail;
        let value_w = (w - self.key_w - trail - 4.0).max(20.0);
        let mut y = 0.0;
        for row in &mut self.rows {
            text::wrap(m, &row.value, KV_VALUE, Weight::Regular, value_w, &mut row.lines);
            let lines = row.lines.len().max(1) as f32;
            row.y = y;
            row.h = KV_ROW_H + (lines - 1.0) * theme::line(KV_LINE);
            y += row.h;
        }
        self.height = y;
        y
    }

    /// The rectangle of row `i` for the list drawn at (`x`, `y`), `w` wide.
    pub fn row_rect(&self, i: usize, x: f32, y: f32, w: f32) -> R {
        self.rows.get(i).map(|r| (x, y + r.y, w, r.h)).unwrap_or((x, y, 0.0, 0.0))
    }

    /// The center of row `i`'s first line, for a trailing control: (x, y) of the
    /// middle of the trail.
    pub fn trail_center(&self, i: usize, x: f32, y: f32, w: f32) -> (f32, f32) {
        let r = self.row_rect(i, x, y, w);
        (r.0 + r.2 - self.trail / 2.0, r.1 + KV_ROW_H / 2.0)
    }

    /// Paints the list at (`x`, `y`), `w` wide: the hover of each row, its key,
    /// its value in `value_color(i)`, and a hairline under every row but the last.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, x: f32, y: f32, w: f32, hover: impl Fn(usize) -> f32, value_color: impl Fn(usize) -> Color) {
        let th = theme::current();
        let muted = th.color("palette.muted");
        let line = th.color("control.separator");
        let last = self.rows.len().saturating_sub(1);
        for (i, row) in self.rows.iter().enumerate() {
            let r = (x, y + row.y, w, row.h);
            if !cv.visible(r.0, r.1, r.2, r.3) {
                continue;
            }
            let h = hover(i);
            if h > 0.0 {
                row_hover(cv, (r.0 - 6.0, r.1 + 2.0, r.2 + 12.0, r.3 - 4.0), h);
            }
            let first = r.1 + KV_ROW_H / 2.0;
            if !row.key.is_empty() {
                text.draw_fit(cv, &row.key, x, (first + KV_KEY * 0.36).round(), KV_KEY, Weight::Mono, muted, self.key_w - 6.0);
            }
            let fg = value_color(i);
            let vx = x + self.key_w;
            let mut base = (first + KV_VALUE * 0.36).round();
            for &(a, b) in &row.lines {
                if let Some(s) = row.value.get(a..b) {
                    text.draw(cv, s, vx, base, KV_VALUE, Weight::Regular, fg);
                }
                base += theme::line(KV_LINE);
            }
            if i < last {
                fill_rect(cv, x, (r.1 + r.3 - 0.5).floor(), w, 1.0, line);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_selected_entry_ignores_the_hover() {
        let r = (0.0, 0.0, 40.0, 40.0);
        let shot = |f: fn(&mut Canvas, R, bool, f32), on: bool, hover: f32| {
            let mut pm = Pixmap::new(40, 40).unwrap();
            f(&mut Canvas::new(pm.as_mut(), 0, 0, 40, 40), r, on, hover);
            pm.take()
        };
        for f in [row_ground as fn(&mut Canvas, R, bool, f32), nav_ground] {
            assert_eq!(shot(f, true, 0.0), shot(f, true, 1.0));
            assert_ne!(shot(f, false, 0.0), shot(f, false, 1.0));
            assert_ne!(shot(f, true, 0.0), shot(f, false, 0.0));
        }
    }

    #[test]
    fn one_line_never_wraps() {
        let mut out = Vec::new();
        assert_eq!(one_line(&[50.0; 4], 40.0, 10.0, 0.0, 218.0, 30.0, 6.0, &mut out), 0);
        assert_eq!(out.len(), 4);
        assert_eq!(one_line(&[50.0; 4], 40.0, 10.0, 0.0, 217.0, 30.0, 6.0, &mut out), 1);
        assert_eq!(out.last(), Some(&(178.0, 0.0, 40.0, 30.0)));
        assert!(out.iter().all(|r| r.1 == 0.0 && r.0 + r.2 <= 227.0));
    }

    #[test]
    fn flow_wraps_rows() {
        let mut out = Vec::new();
        let bottom = flow([40.0, 40.0, 40.0, 200.0], 10.0, 5.0, 100.0, 30.0, 6.0, &mut out);
        assert_eq!(out[0], (10.0, 5.0, 40.0, 30.0));
        assert_eq!(out[1], (56.0, 5.0, 40.0, 30.0));
        // The third does not fit beside them: a new row.
        assert_eq!(out[2], (10.0, 41.0, 40.0, 30.0));
        // Wider than a row: cut to the row, alone on its own.
        assert_eq!(out[3], (10.0, 77.0, 100.0, 30.0));
        assert_eq!(bottom, 107.0);
        assert_eq!(flow([], 0.0, 9.0, 100.0, 30.0, 6.0, &mut out), 9.0);
        assert!(out.is_empty());
    }
}

#[cfg(test)]
mod avatar_tests {
    use super::*;

    struct Fixed;
    impl Metrics for Fixed {
        fn adv(&self, _: char, _: f32, _: Weight) -> f32 {
            7.0
        }
    }

    #[test]
    fn initials_take_first_and_last_words() {
        assert_eq!(initials("Ada King Lovelace"), "AL");
        assert_eq!(initials("  émile  "), "É");
        assert_eq!(initials("ß x"), "SSX");
        assert_eq!(initials(""), "?");
    }

    #[test]
    fn a_name_keeps_its_hash() {
        assert_eq!(name_hash("Ada"), name_hash("Ada"));
        assert_ne!(name_hash("Ada"), name_hash("Bob"));
    }

    #[test]
    fn avatar_photo_is_a_disc_of_the_center() {
        // A 4x2 image: red on the left half, blue on the right quarter.
        let mut px = Vec::new();
        for _y in 0..2 {
            for x in 0..4 {
                px.extend_from_slice(if x < 3 { &[255, 0, 0, 255] } else { &[0, 0, 255, 255] });
            }
        }
        let p = avatar_photo(&px, 4, 2, 20).unwrap();
        assert_eq!((p.width(), p.height()), (20, 20));
        // The corners are outside the disc.
        assert_eq!(p.pixel(0, 0).unwrap().alpha(), 0);
        // The center is opaque and comes from the middle square (red).
        let c = p.pixel(10, 10).unwrap();
        assert_eq!(c.alpha(), 255);
        assert!(c.red() > 200 && c.blue() < 60);
        assert!(avatar_photo(&px, 5, 2, 20).is_none());
    }

    #[test]
    fn key_value_wraps_and_sizes_rows() {
        let mut kv = KeyValue::default();
        let h = kv.layout(&Fixed, [("home", "Via Roma 1\n00100 Roma"), ("", "short")], 300.0, 36.0);
        assert_eq!(kv.rows[0].key, "HOME");
        // "HOME" is 28 px: the column is at least 64.
        assert_eq!(kv.key_w, 64.0);
        assert_eq!(kv.rows[0].h, KV_ROW_H + KV_LINE);
        assert_eq!(kv.rows[1].y, KV_ROW_H + KV_LINE);
        assert_eq!(h, 2.0 * KV_ROW_H + KV_LINE);
        // Reused: fewer rows the second time, no key at all.
        kv.layout(&Fixed, [("", "one")], 300.0, 0.0);
        assert_eq!((kv.rows.len(), kv.key_w), (1, 0.0));
        assert_eq!(kv.row_rect(0, 10.0, 5.0, 300.0), (10.0, 5.0, 300.0, KV_ROW_H));
    }
}
