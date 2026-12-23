//! Painting the preview: the card (`lite_ui::preview`), then what is in it.
//! While a file is read its thumbnail, whatever size there is, or its icon is
//! already where the content will be.

use lite_ui::anim::Fades;
use lite_ui::button::{Button, ButtonKind, IconButton};
use lite_ui::canvas::{clipped, fill_circle, fill_rrect, shadow};
use lite_ui::code::highlight::Deco;
use lite_ui::data::row_hover;
use lite_ui::imageview::Quality;
use lite_ui::media::{self, Shape};
use lite_ui::preview;
use lite_ui::richtext;
use lite_ui::tiny_skia::PixmapPaint;
use lite_ui::transport::{self, Part};
use lite_ui::{icon, icons, rgba, theme, Canvas, Text, Weight, R};

use super::load::Kind;
use super::{Body, PHit, Preview, Rich, ROW};
use crate::model;
use crate::thumbs::{Req, Source, Thumbs};
use crate::view::{baseline, draw_icon, entry_icon};
use crate::{gallery, t, Hit};

/// The height of the button that opens a file without a preview.
const BUTTON_H: f32 = 34.0;

/// Where a document's lines start: in the middle of a wide card.
pub fn rich_origin(b: R, r: &Rich) -> (f32, f32) {
    ((b.0 + ((b.2 - 8.0 - r.width) / 2.0).max(0.0)).round(), b.1 + 8.0 - r.scroll.offset())
}

/// The line under the name: what it is, how big, from when.
pub fn line(p: &Preview, place: Option<&str>) -> String {
    let Some(e) = &p.file else { return String::new() };
    let items = |n: usize| lite_ui::i18n::tp("plugin.files.status.items", n as i64, &[]);
    let mut v: Vec<String> = Vec::new();
    if let Some(p) = place {
        v.push(p.to_string());
    }
    match &p.body {
        Body::Video(s) if s.width > 0 => {
            v.push(format!("{} × {}", s.width, s.height));
            if s.duration > 0.0 {
                v.push(transport::clock(s.duration));
            }
        }
        Body::Audio(a) => v.extend(a.tags.duration.map(transport::clock)),
        Body::Rows(r) => {
            v.push(items(r.count));
            if r.archive.is_some() {
                v.push(lite_ui::i18n::tf("plugin.files.archive.unpacked", &[("size", &model::format_size(r.bytes.unwrap_or(0)))]));
                if r.cut {
                    v.push(t("plugin.files.archive.truncated").to_string());
                }
            } else {
                v.extend(r.bytes.map(model::format_size));
            }
        }
        _ => {
            if let (Kind::Picture, Some((w, h))) = (p.kind, e.dims) {
                v.push(format!("{w} × {h}"));
            } else if let (true, Some(n)) = (e.dir, e.count) {
                v.push(items(n as usize));
            }
        }
    }
    if !e.dir && !matches!(&p.body, Body::Rows(r) if r.archive.is_some()) {
        v.push(model::format_size(e.size));
    }
    v.push(crate::ops::when_label(e.modified, gallery::today()));
    v.join(" · ")
}

/// Paints the preview. `nothing`: what the side panel says with no single file
/// selected (a line and one under it). `live`: it takes the pointer.
#[allow(clippy::too_many_arguments)]
pub fn paint(p: &mut Preview, cv: &mut Canvas, text: &mut Text, thumbs: Option<&mut Thumbs>, fx: &Fades<Hit>, place: Option<&str>, nothing: (&str, &str), hits: &mut Vec<(R, Hit)>, live: bool) {
    let Some(f) = p.frame else { return };
    let hv = |h: PHit| if live { fx.get(Hit::Look(h)) } else { 0.0 };
    let mut on = |r: R, h: PHit| {
        if live {
            hits.push((r, Hit::Look(h)));
        }
    };
    on(f.card, PHit::Body);
    let Some(e) = p.file.clone() else {
        preview::paint(cv, text, &p.parts, "ui/folder", nothing.0, nothing.1);
        return;
    };
    let parts = p.parts.clone();
    preview::paint(cv, text, &parts, entry_icon(&e), &e.name, &line(p, place));
    let muted = theme::current().color("palette.muted");
    for (r, h) in parts.actions.iter().zip(p.actions()) {
        let ic = match h {
            PHit::Extract => "ui/archive",
            PHit::Open if e.dir => "ui/folder-open",
            PHit::Open => "ui/expand",
            PHit::Expand => "ui/zoom-in",
            PHit::Prev => "ui/chevron-left",
            PHit::Next => "ui/chevron-right",
            _ => "ui/close",
        };
        on(*r, h);
        IconButton::new(ic).size(preview::GLYPH).color(muted).paint(cv, *r, hv(h));
    }
    p.seen();
    if cv.visible(parts.body.0, parts.body.1, parts.body.2, parts.body.3) {
        // A scroll or a hover's damage is inside the body: no layer needed.
        body(p, cv, text, thumbs, &hv, &mut on);
    } else {
        body_hits(p, &mut on);
    }
    foot(p, cv, text, &hv, &mut on);
}

/// What the body takes, in the order it is painted.
fn body_hits(p: &Preview, on: &mut impl FnMut(R, PHit)) {
    let b = p.parts.body;
    match &p.body {
        Body::Rows(r) if r.archive.is_some() => {
            let mut top = b.1;
            if !r.dir.is_empty() {
                on((b.0, b.1, b.2, ROW), PHit::Up);
                top += ROW;
            }
            let off = r.scroll.offset();
            for (k, row) in r.rows.iter().enumerate() {
                let y = top + k as f32 * ROW - off;
                let (y0, y1) = (y.max(top), (y + ROW).min(b.1 + b.3));
                if row.1 && y1 > y0 {
                    on((b.0, y0, b.2, y1 - y0), PHit::Row(k as u16));
                }
            }
        }
        Body::Plain | Body::NoPlayer => on(open_rect(b), PHit::OpenBig),
        Body::Audio(_) if p.wave.2 > 0.0 => on(p.wave, PHit::Wave),
        _ => {}
    }
}

fn open_rect(b: R) -> R {
    let w = 200.0f32.min(b.2);
    ((b.0 + (b.2 - w) / 2.0).round(), (b.1 + b.3 / 2.0 + 44.0).min(b.1 + b.3 - BUTTON_H).round(), w, BUTTON_H)
}

fn body(p: &mut Preview, cv: &mut Canvas, text: &mut Text, thumbs: Option<&mut Thumbs>, hv: &impl Fn(PHit) -> f32, on: &mut impl FnMut(R, PHit)) {
    let th = theme::current();
    let (fg, muted, faint, accent) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.faint"), th.color("palette.accent"));
    let b = p.parts.body;
    let mid = (b.0 + b.2 / 2.0, b.1 + b.3 / 2.0);
    body_hits(p, on);
    let film = p.film_shows();
    let rough = p.rough;
    let (wave, state) = (p.wave, p.transport());
    match &mut p.body {
        Body::Waiting | Body::Video(_) => {
            if !film {
                poster(p, cv, thumbs);
            }
            if let (Body::Video(_), false) = (&p.body, film) {
                if let Some(err) = &p.failed {
                    let s = lite_ui::i18n::tf("plugin.files.preview.cannotPreview", &[("message", err)]);
                    let w = (text.width(&s, 12.5, Weight::Medium) + 24.0).min(b.2);
                    let r = ((mid.0 - w / 2.0).round(), (mid.1 + 40.0).round(), w, 28.0);
                    fill_rrect(cv, r.0, r.1, r.2, r.3, 14.0, rgba(0, 0, 0, 0.6));
                    text.draw_fit(cv, &s, r.0 + 12.0, baseline(r, 12.5), 12.5, Weight::Medium, rgba(255, 255, 255, 1.0), w - 24.0);
                }
                if !state.playing {
                    fill_circle(cv, mid.0, mid.1, 28.0, rgba(0, 0, 0, 0.55));
                    icon::draw(cv, "ui/play", mid.0 + 2.0, mid.1, 26.0, rgba(255, 255, 255, 1.0));
                }
            }
        }
        Body::Picture(pic) => {
            let q = if rough { Quality::Fast } else { Quality::Best };
            let d = pic.iv.dest();
            if p.kind == Kind::Pdf || p.kind == Kind::Office {
                let (x, y) = (d.0.max(b.0), d.1.max(b.1));
                let (w, h) = ((d.0 + d.2).min(b.0 + b.2) - x, (d.1 + d.3).min(b.1 + b.3) - y);
                shadow(cv, x, y, w, h, 2.0, 3, 0.06, 2.0);
            }
            pic.iv.paint(cv, pic.pixmap().as_ref(), q);
        }
        Body::Audio(a) => {
            let room = if wave.2 > 0.0 { b.3 - wave.3 - 12.0 } else { b.3 };
            let title = if a.tags.title.is_empty() { p.file.as_ref().map_or("", |e| e.name.as_str()) } else { a.tags.title.as_str() };
            let who = [a.tags.artist.as_str(), a.tags.album.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
            let words = if who.is_empty() { 34.0 } else { 54.0 };
            let side = (room - words - 8.0).min(b.2 - 16.0).clamp(0.0, 320.0).floor();
            let top = (b.1 + (room - side - words) / 2.0).max(b.1).round();
            if side >= 40.0 {
                let r = ((mid.0 - side / 2.0).round(), top, side, side);
                media::artwork(cv, r, a.cover.as_ref(), "ui/music", Shape::Square);
            }
            let y = if side >= 40.0 { top + side } else { b.1 };
            let center = |cv: &mut Canvas, text: &mut Text, s: &str, y: f32, size: f32, w: Weight, c| {
                let tw = text.width(s, size, w).min(b.2);
                text.draw_fit(cv, s, (mid.0 - tw / 2.0).round(), y.round(), size, w, c, b.2);
            };
            center(cv, text, title, y + 26.0, 15.0, Weight::Medium, fg);
            if !who.is_empty() {
                center(cv, text, &who, y + 46.0, 12.5, Weight::Regular, muted);
            }
            if let (Some((lo, hi)), true) = (&a.peaks, wave.2 > 0.0) {
                transport::paint_wave(cv, wave, lo, hi, &state);
            }
            if let Some(err) = &p.failed {
                center(cv, text, err, b.1 + b.3 - 4.0, 12.0, Weight::Regular, th.color("palette.danger"));
            }
        }
        Body::Code(c) => {
            let mut d = Deco { hl: &mut c.hl, matches: None, flash: None };
            c.view.paint(cv, text, &mut d, &c.styles);
        }
        Body::Rich(r) => {
            let o = rich_origin(b, r);
            clipped(cv, b, |cv| richtext::paint(cv, text, &r.lay, o, &richtext::Colors::current(), |_, _, _| false));
            r.scroll.paint_bar(cv, b);
        }
        Body::Rows(r) => {
            let mut list = b;
            if !r.dir.is_empty() {
                let row = (b.0, b.1, b.2, ROW);
                row_hover(cv, row, hv(PHit::Up));
                icons::arrow_up(cv, row.0 + 18.0, row.1 + ROW / 2.0, 16.0, muted);
                text.draw_fit(cv, &r.dir, row.0 + 36.0, baseline(row, 13.0), 13.0, Weight::Medium, fg, row.2 - 48.0);
                list = (b.0, b.1 + ROW, b.2, (b.3 - ROW).max(0.0));
            }
            if r.rows.is_empty() {
                text.draw_center(cv, t(if r.archive.is_some() { "plugin.files.archive.empty" } else { "plugin.files.empty.folder" }), mid.0, list.1 + 40.0, 13.0, Weight::Regular, muted);
            }
            let off = r.scroll.offset();
            clipped(cv, list, |cv| {
                let from = (off / ROW).floor().max(0.0) as usize;
                for (k, (name, dir, size)) in r.rows.iter().enumerate().skip(from) {
                    let row = (list.0, list.1 + k as f32 * ROW - off, list.2, ROW);
                    if row.1 > list.1 + list.3 {
                        break;
                    }
                    if !cv.visible(row.0, row.1, row.2, row.3) {
                        continue;
                    }
                    if *dir && r.archive.is_some() {
                        row_hover(cv, row, hv(PHit::Row(k as u16)));
                    }
                    let ic = if *dir { crate::view::folder_icon(name) } else { icon_of(name) };
                    draw_icon(cv, ic, row.0 + 18.0, row.1 + ROW / 2.0, 16.0, if *dir { accent } else { muted });
                    let right = if *dir { String::new() } else { model::format_size(*size) };
                    let rw = if right.is_empty() { 0.0 } else { text.width(&right, 12.0, Weight::Regular) + 12.0 };
                    text.draw_fit(cv, name, row.0 + 36.0, baseline(row, 13.0), 13.0, Weight::Regular, fg, row.2 - 46.0 - rw);
                    if !right.is_empty() {
                        text.draw_right(cv, &right, row.0 + row.2 - 10.0, baseline(row, 12.0), 12.0, Weight::Regular, muted);
                    }
                }
            });
            r.scroll.paint_bar(cv, list);
        }
        Body::Font { lines, scroll, .. } => {
            let mut y = b.1 + 8.0 - scroll.offset();
            clipped(cv, b, |cv| {
                for l in lines.iter() {
                    let h = l.height() as f32 / cv.scale();
                    if cv.visible(b.0, y, b.2, h) {
                        cv.draw_device_pixmap(b.0 + 4.0, y.round(), l.as_ref(), &PixmapPaint::default());
                    }
                    y += h + 10.0;
                }
            });
            scroll.paint_bar(cv, b);
        }
        Body::NoPlayer | Body::Plain => {
            let Some(e) = &p.file else { return };
            let why = if matches!(p.body, Body::NoPlayer) { "lite.files.no_ffmpeg" } else { "plugin.files.preview.noneForType" };
            let side = 72.0f32.min(b.3 * 0.4);
            draw_icon(cv, entry_icon(e), mid.0, mid.1 - 34.0, side, if e.dir { accent } else { faint });
            let mut lines = Vec::new();
            text.wrap(t(why), 13.0, Weight::Regular, (b.2 - 16.0).min(420.0), &mut lines);
            for (k, &(a, z)) in lines.iter().take(2).enumerate() {
                text.draw_center(cv, t(why)[a..z].trim_end(), mid.0, (mid.1 + 20.0 + k as f32 * 18.0).round(), 13.0, Weight::Regular, muted);
            }
            let r = open_rect(b);
            Button::new(t("plugin.files.ctx.open"), ButtonKind::Secondary).paint(cv, text, r, hv(PHit::OpenBig));
        }
    }
}

/// The icon of a name inside a folder or an archive.
fn icon_of(name: &str) -> &'static str {
    use crate::model::Class;
    match Class::of(std::path::Path::new(name), false) {
        Class::Image => "ui/image",
        Class::Pdf => "ui/doc",
        Class::Video => "ui/video",
        Class::Audio => "ui/music",
        Class::Archive => "ui/archive",
        _ => "ui/file",
    }
}

/// The picture that stands in: the thumbnail nearest in size, stretched, or
/// the file's icon. A video's is asked for: it shows until the first frame.
fn poster(p: &Preview, cv: &mut Canvas, thumbs: Option<&mut Thumbs>) {
    let Some(e) = &p.file else { return };
    let r = p.picture_rect();
    let k = cv.scale();
    let (w, h) = ((r.2 * k).round() as u32, (r.3 * k).round() as u32);
    let pm = match thumbs {
        Some(th) if p.kind.has_thumb() && w > 0 && h > 0 => {
            let exact = th.get(&e.rel, w, h);
            if exact.is_none() && p.kind == Kind::Video && p.settled() && !th.failed(&e.rel, e.modified) {
                th.add(vec![Req { rel: e.rel.clone(), path: p.path.clone(), len: e.size, mtime: e.modified, w, h, src: Source::Video, round: 0.0 }]);
            }
            exact.or_else(|| th.near(&e.rel, w, h))
        }
        _ => None,
    };
    // Files flying by: the fast way; finely once it stays.
    let q = if p.settled() { Quality::Best } else { Quality::Fast };
    match pm {
        Some(pm) => lite_ui::imageview::paint_scaled(cv, pm.as_ref().as_ref(), r, p.parts.body, q),
        None => {
            let th = theme::current();
            if p.kind == Kind::Video {
                fill_rrect(cv, r.0, r.1, r.2, r.3, 6.0, th.color("control.field"));
            }
            let c = if e.dir { th.color("palette.accent") } else { th.color("palette.faint") };
            draw_icon(cv, entry_icon(e), r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 64.0f32.min(r.3 * 0.5), c);
        }
    }
}

fn foot(p: &Preview, cv: &mut Canvas, text: &mut Text, hv: &impl Fn(PHit) -> f32, on: &mut impl FnMut(R, PHit)) {
    let r = p.parts.foot;
    if r.3 <= 0.0 {
        return;
    }
    if p.bar.play.2 > 0.0 {
        for (r, part) in p.bar.hits() {
            on(r, PHit::Bar(part));
        }
        transport::paint(cv, text, &p.bar, &p.transport(), |part| if part == Part::Seek && p.seeking.is_some() { 1.0 } else { hv(PHit::Bar(part)) });
        return;
    }
    let Some((page, pages)) = p.pages() else { return };
    let th = theme::current();
    let (cx, cy) = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
    let label = format!("{} / {pages}", page + 1);
    let lw = text.width(&label, 12.5, Weight::Regular).max(48.0);
    for (x, h, ic, can) in [(cx - lw / 2.0 - 44.0, PHit::PageUp, "ui/chevron-left", page > 0), (cx + lw / 2.0 + 12.0, PHit::PageDown, "ui/chevron-right", page + 1 < pages)] {
        let b = (x.round(), (cy - 16.0).round(), 32.0, 32.0);
        on(b, h);
        IconButton::new(ic).size(preview::GLYPH).disabled(!can).paint(cv, b, hv(h));
    }
    text.draw_center(cv, &label, cx, baseline((r.0, r.1, r.2, r.3), 12.5), 12.5, Weight::Regular, th.color("palette.muted"));
}
