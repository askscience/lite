//! The column of Sources: the smart views with their counts, then under
//! SUBSCRIPTIONS the folders (a chevron folds them) with their feeds, and the
//! feeds without a folder, each with its icon (a letter until the icon is
//! there) and its unread count.

use std::rc::Rc;

use lite_ui::canvas::{clipped, fill_rrect};
use lite_ui::tiny_skia::{Color, FilterQuality, Pixmap, PixmapPaint, Transform};
use lite_ui::{parts, theme, Canvas, Text, Weight, R};

use crate::images::{Fit, Req};
use crate::model::{self, Scope, VIEWS};
use crate::{icons, t, Feeds, Hit};

pub const ROW_H: f32 = 36.0;
const GAP: f32 = 2.0;
const HEAD_H: f32 = 24.0;
/// Each folder level moves a row right by this.
const INDENT: f32 = 16.0;
pub const ICON: u32 = 18;
pub const ICON_FIT: Fit = Fit::Cover { w: ICON, h: ICON, round: 5 };

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SideKind {
    /// `VIEWS[n]`.
    View(usize),
    Heading,
    /// `groups[n]`.
    Folder(usize),
    /// `feeds[n]`, in a folder or not.
    Feed(usize, bool),
}

#[derive(Clone, Copy, Debug)]
pub struct SideRow {
    /// Top, from the top of the rail's content.
    pub y: f32,
    pub h: f32,
    pub kind: SideKind,
}

#[derive(Default)]
pub struct SideLay {
    pub rows: Vec<SideRow>,
    pub height: f32,
}

impl SideLay {
    fn first_at(&self, y: f32) -> usize {
        self.rows.partition_point(|r| r.y + r.h <= y)
    }
}

/// What a row shows before its label.
enum Glyph {
    Icon(&'static str),
    Chevron(bool),
    Feed(Option<Rc<Pixmap>>, String),
}

/// Draws `pm` into `r`: whole pixels when it has the box's size, scaled otherwise.
pub fn draw_picture(cv: &mut Canvas, pm: &Pixmap, r: R) {
    let (x, y) = (r.0.round(), r.1.round());
    let s = cv.scale();
    if (pm.width() as f32 - r.2 * s).abs() < 1.0 && (pm.height() as f32 - r.3 * s).abs() < 1.0 {
        cv.draw_device_pixmap(x, y, pm.as_ref(), &PixmapPaint::default());
    } else if (pm.width() as f32 - r.2).abs() < 1.0 && (pm.height() as f32 - r.3).abs() < 1.0 {
        cv.draw_pixmap(x as i32, y as i32, pm.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
    } else {
        let (kx, ky) = (r.2 / pm.width().max(1) as f32, r.3 / pm.height().max(1) as f32);
        let paint = PixmapPaint { quality: FilterQuality::Bilinear, ..PixmapPaint::default() };
        cv.draw_pixmap(0, 0, pm.as_ref(), &paint, Transform::from_row(kx, 0.0, 0.0, ky, x, y), None);
    }
}

/// A feed's icon in an `s` px box at (`x`, `y`): the picture, or its letter
/// on a tinted square.
pub fn feed_icon(cv: &mut Canvas, text: &mut Text, x: f32, y: f32, s: f32, pm: Option<&Pixmap>, letter: &str) {
    match pm {
        Some(pm) => draw_picture(cv, pm, (x, y, s, s)),
        None => {
            let th = theme::current();
            fill_rrect(cv, x, y, s, s, 5.0 * s / 18.0, th.color("palette.soft"));
            text.draw_center(cv, letter, x + s / 2.0, (y + s / 2.0 + s * 0.58 * 0.36).round(), (s * 0.58).round(), Weight::Medium, th.color("palette.muted"));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_row(cv: &mut Canvas, text: &mut Text, r: R, depth: u8, glyph: Glyph, label: &str, count: i64, active: bool, bold: bool, hover: f32, failing: bool) {
    let th = theme::current();
    lite_ui::data::row_ground(cv, r, active, hover);
    let (fg, muted) = (if active { th.accent_ink() } else { th.color("palette.text") }, th.color("palette.muted"));
    let cy = r.1 + r.3 / 2.0;
    let gx = r.0 + 10.0 + depth as f32 * INDENT;
    match glyph {
        Glyph::Icon(name) => {
            lite_ui::icon::draw(cv, name, gx + 8.0, cy, 17.0, if active { fg } else { muted });
        }
        Glyph::Chevron(open) => {
            if open {
                icons::chevron_down(cv, gx + 8.0, cy, 14.0, muted);
            } else {
                icons::chevron_right(cv, gx + 8.0, cy, 14.0, muted);
            }
        }
        Glyph::Feed(pm, letter) => feed_icon(cv, text, gx - 1.0, (cy - 9.0).round(), ICON as f32, pm.as_deref(), &letter),
    }
    let lx = gx + 16.0 + 9.0;
    let mut right = r.0 + r.2 - 10.0;
    if count > 0 {
        let s = count.to_string();
        right = text.draw_right(cv, &s, right, (cy + parts::SMALL * 0.36).round(), parts::SMALL, Weight::Regular, muted) - 8.0;
    }
    if failing {
        icons::warning(cv, right - 6.5, cy, 13.0, warn_color(muted));
        right -= 13.0 + 6.0;
    }
    let weight = if active || bold { Weight::Medium } else { Weight::Regular };
    text.draw_fit(cv, label, lx, (cy + 14.0 * 0.36).round(), 14.0, weight, fg, (right - lx).max(0.0));
}

/// LiteAura's `--warning`, else the muted color: the danger color, softened.
fn warn_color(muted: Color) -> Color {
    let th = theme::current();
    lite_ui::color::mix(muted, th.color("palette.danger"), 0.7)
}

impl Feeds {
    fn view_count(&self, i: usize) -> i64 {
        VIEWS[i].count.map(|k| self.counts[k].as_i64().unwrap_or(0)).unwrap_or(0)
    }

    pub fn layout_side(&mut self) {
        let mut rows = Vec::new();
        let mut y = 0.0;
        let podcasts = self.feeds.iter().any(|f| f.kind == "podcast");
        for (i, v) in VIEWS.iter().enumerate() {
            let n = self.view_count(i);
            // Its own page.
            if v.id == "starred" {
                continue;
            }
            if (v.id == "queue" || v.id == "downloads") && n == 0 {
                continue;
            }
            if v.id == "podcasts" && !podcasts && n == 0 {
                continue;
            }
            rows.push(SideRow { y, h: ROW_H, kind: SideKind::View(i) });
            y += ROW_H + GAP;
        }
        if !self.feeds.is_empty() {
            y += 14.0;
            rows.push(SideRow { y, h: HEAD_H, kind: SideKind::Heading });
            y += HEAD_H;
            for (gi, g) in self.groups.iter().enumerate() {
                rows.push(SideRow { y, h: ROW_H, kind: SideKind::Folder(gi) });
                y += ROW_H + GAP;
                if !self.collapsed.contains(&g.id) {
                    for &fi in &g.feeds {
                        rows.push(SideRow { y, h: ROW_H, kind: SideKind::Feed(fi, true) });
                        y += ROW_H + GAP;
                    }
                }
            }
            for &fi in &self.loose {
                rows.push(SideRow { y, h: ROW_H, kind: SideKind::Feed(fi, false) });
                y += ROW_H + GAP;
            }
        }
        self.side = SideLay { rows, height: y + 24.0 };
        self.side_scroll.layout(self.side.height, self.lay.side.3);
    }

    /// The rail's rows on screen: (index, rectangle).
    fn side_visible(&self) -> Vec<(usize, R)> {
        let a = self.lay.side;
        let off = self.side_scroll.offset();
        let inset = parts::SIDE_PAD;
        let mut out = Vec::new();
        for (i, row) in self.side.rows.iter().enumerate().skip(self.side.first_at(off)) {
            let y = a.1 + row.y - off;
            if y > a.1 + a.3 {
                break;
            }
            out.push((i, (a.0 + inset, y, a.2 - 2.0 * inset, row.h)));
        }
        out
    }

    pub fn side_images(&self, reqs: &mut Vec<Req>) {
        if !self.lay.rail {
            return;
        }
        for (i, _) in self.side_visible() {
            if let SideKind::Feed(f, _) = self.side.rows[i].kind {
                let f = &self.feeds[f];
                if !f.icon_url.is_empty() {
                    reqs.push(Req { url: f.icon_url.clone(), fit: ICON_FIT, private_ok: Feeds::private_feed(&f.url) });
                }
            }
        }
    }

    pub fn paint_side(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        let a = self.lay.side;
        if self.lay.ground.2 > 0.0 {
            parts::side_ground(cv, self.lay.ground);
        }
        let vis = self.side_visible();
        for &(i, r) in &vis {
            let top = r.1.max(a.1);
            let bottom = (r.1 + r.3).min(a.1 + a.3);
            if bottom <= top {
                continue;
            }
            match self.side.rows[i].kind {
                SideKind::Heading => {}
                SideKind::Folder(_) => {
                    hits.push(((r.0, top, r.2, bottom - top), Hit::Side(i as u16)));
                    hits.push(((r.0, top, 32.0, bottom - top), Hit::Fold(i as u16)));
                }
                _ => hits.push(((r.0, top, r.2, bottom - top), Hit::Side(i as u16))),
            }
        }
        self.side_scroll.pane(cv, a);
        if !cv.visible(a.0, a.1, a.2, a.3) {
            return;
        }
        let th = theme::current();
        let muted = th.color("palette.muted");
        let view_counts: Vec<i64> = (0..VIEWS.len()).map(|i| self.view_count(i)).collect();
        let Feeds { side, feeds, groups, collapsed, scope, text, fx, images, side_scroll, .. } = self;
        clipped(cv, a, |cv| {
            for &(i, r) in &vis {
                if !cv.visible(r.0, r.1, r.2, r.3) {
                    continue;
                }
                let hover = fx.get(Hit::Side(i as u16)).max(fx.get(Hit::Fold(i as u16)));
                match side.rows[i].kind {
                    SideKind::View(v) => {
                        let view = &VIEWS[v];
                        let active = *scope == Scope::View(view.id);
                        paint_row(cv, text, r, 0, Glyph::Icon(view.icon), t(model::view_label(view.id)), view_counts[v], active, false, hover, false);
                    }
                    SideKind::Heading => {
                        text.draw(cv, t("plugin.feeds.subscriptions"), r.0 + 10.0, (r.1 + 15.0).round(), parts::SMALL, Weight::Medium, muted);
                    }
                    SideKind::Folder(g) => {
                        let g = &groups[g];
                        let open = !collapsed.contains(&g.id);
                        let active = *scope == Scope::Folder(g.id.clone());
                        paint_row(cv, text, r, 0, Glyph::Chevron(open), &g.name, g.unread, active, true, hover, false);
                    }
                    SideKind::Feed(f, nested) => {
                        let f = &feeds[f];
                        let pm = if f.icon_url.is_empty() { None } else { images.get(&(f.icon_url.clone(), ICON_FIT.at(cv.scale()))) };
                        let active = *scope == Scope::Feed(f.id.clone());
                        paint_row(cv, text, r, nested as u8, Glyph::Feed(pm, model::initial(&f.title)), &f.title, f.unread, active, false, hover, f.failing);
                    }
                }
            }
        });
        if side_scroll.scrolls() {
            side_scroll.paint_bar(cv, a);
        }
    }
}
