//! The player's faces in the window: the bar at the bottom (a mini player
//! under 700 px), the now-playing page and the queue panel.
//!
//! The position moves on its own from the last published state
//! (`PlayerState::position_now`), so playing costs one small repaint of the
//! progress row every quarter second (`progress_areas`) and no message from
//! the player; paused, nothing is repainted.

use lite_ui::button::{Button, ButtonKind};
use lite_ui::canvas::{fill_circle, fill_rect, fill_rrect};
use lite_ui::geom::R;
use lite_ui::media::{self, Shape};
use lite_ui::{icon, theme, widgets, Canvas, Weight};
use lite_music_core::library::{self, TrackFilter};

use crate::covers::Key;
use crate::model::clock;
use crate::view::{baseline, cover, with_alpha};
use crate::{t, Drag, Hit, Music, PHit, USER};

const QROW: f32 = 48.0;
const QHEAD: f32 = 48.0;

pub fn height(compact: bool) -> f32 {
    if compact { 64.0 } else { 78.0 }
}

/// Where the parts of the bar or the now-playing page are.
#[derive(Default, Debug, Clone)]
pub struct Parts {
    pub art: R,
    pub titles: R,
    pub play: R,
    pub prev: Option<R>,
    pub next: R,
    pub shuffle: Option<R>,
    pub repeat: Option<R>,
    pub fav: Option<R>,
    pub mute: Option<R>,
    pub volume: Option<R>,
    pub queue: Option<R>,
    pub close: Option<R>,
    /// The progress track (x0, y, width, height) and the row repainted with it.
    pub seek: R,
    pub seek_row: R,
    /// Where the elapsed and total times are drawn (left, right edges).
    pub times: Option<(f32, f32, f32)>,
}

fn sq(cx: f32, cy: f32, s: f32) -> R {
    (cx - s / 2.0, cy - s / 2.0, s, s)
}

pub fn bar_parts(p: &Music) -> Parts {
    let r = p.lay.player;
    let w = r.2;
    if p.lay.compact {
        let cy = r.1 + 3.0 + (r.3 - 3.0) / 2.0;
        return Parts {
            art: (10.0, cy - 22.0, 44.0, 44.0),
            titles: (0.0, r.1 + 3.0, w - 100.0, r.3 - 3.0),
            play: sq(w - 76.0, cy, 44.0),
            next: sq(w - 30.0, cy, 40.0),
            seek: (0.0, r.1, w, 3.0),
            seek_row: (0.0, r.1, w, 3.0),
            ..Parts::default()
        };
    }
    let cx = (w / 2.0).max(300.0).min(w - 220.0);
    let cy = r.1 + 28.0;
    let track_w = (w * 0.38).clamp(160.0, 520.0);
    let sx = cx - track_w / 2.0;
    let sy = r.1 + 58.0;
    let right = w - 14.0;
    Parts {
        art: (14.0, r.1 + 13.0, 52.0, 52.0),
        titles: (0.0, r.1, (sx - 110.0).max(140.0), r.3),
        play: sq(cx, cy, 40.0),
        prev: Some(sq(cx - 46.0, cy, 34.0)),
        next: sq(cx + 46.0, cy, 34.0),
        shuffle: Some(sq(cx - 92.0, cy, 34.0)),
        repeat: Some(sq(cx + 92.0, cy, 34.0)),
        queue: None,
        fav: Some(sq(right - 150.0, r.1 + r.3 / 2.0, 34.0)),
        mute: Some(sq(right - 114.0, r.1 + r.3 / 2.0, 34.0)),
        volume: Some((right - 92.0, r.1 + r.3 / 2.0 - 12.0, 90.0, 24.0)),
        close: None,
        seek: (sx, sy - 2.0, track_w, 4.0),
        seek_row: (sx - 56.0, sy - 10.0, track_w + 112.0, 20.0),
        times: Some((sx - 8.0, sx + track_w + 8.0, sy + 4.0)),
    }
}

pub fn now_parts(p: &Music) -> Parts {
    let (w, h) = (p.w, p.h);
    let side = (w - 48.0).min(h - 330.0).clamp(120.0, 380.0);
    let art = ((w - side) / 2.0, 64.0, side, side);
    let mut y = art.1 + side + 20.0;
    let titles = (24.0, y, w - 48.0, 52.0);
    y += 64.0;
    let track_w = (w - 48.0).min(520.0);
    let sx = (w - track_w) / 2.0;
    let seek = (sx, y, track_w, 4.0);
    let seek_row = (sx - 4.0, y - 10.0, track_w + 8.0, 40.0);
    let times = Some((sx, sx + track_w, y + 26.0));
    y += 64.0;
    let cx = w / 2.0;
    let mut out = Parts {
        art,
        titles,
        play: sq(cx, y, 56.0),
        prev: Some(sq(cx - 70.0, y, 44.0)),
        next: sq(cx + 70.0, y, 44.0),
        shuffle: Some(sq(cx - 136.0, y, 40.0)),
        repeat: Some(sq(cx + 136.0, y, 40.0)),
        // After the window controls (lite-ui's chrome).
        close: Some((lite_ui::chrome::INSET - 6.0, 10.0, 40.0, 40.0)),
        queue: Some((w - 50.0, 10.0, 40.0, 40.0)),
        seek,
        seek_row,
        times,
        ..Parts::default()
    };
    y += 56.0;
    let vw = track_w.min(260.0);
    let vx = (w - vw) / 2.0 + 20.0;
    out.fav = Some(sq(vx - 66.0, y, 36.0));
    out.mute = Some(sq(vx - 26.0, y, 36.0));
    out.volume = Some((vx, y - 12.0, vw - 20.0, 24.0));
    out
}

/// What a quarter-second repaint covers while playing.
pub fn progress_areas(p: &Music) -> Vec<R> {
    if p.w < 1.0 || !p.has_player() || p.ps.live {
        return Vec::new();
    }
    let parts = if p.now_open { now_parts(p) } else { bar_parts(p) };
    let mut out = vec![lite_ui::geom::inflate(parts.seek_row, 2.0)];
    if let Some((l, r, y)) = parts.times {
        out.push((l - 60.0, y - 14.0, 62.0, 20.0));
        out.push((r - 2.0, y - 14.0, 62.0, 20.0));
    }
    out
}

/// The fraction played (the drag's while seeking).
pub fn fraction(p: &Music) -> f32 {
    if let Some(Drag::Seek(f)) = p.drag {
        return f;
    }
    if p.ps.duration > 0.0 {
        (p.ps.position_now() / p.ps.duration) as f32
    } else {
        0.0
    }
}

fn title_and_sub(p: &Music) -> (String, String) {
    let ps = &p.ps;
    let title = if ps.kind == "station" {
        if ps.station.is_empty() { t("plugin.music.fallback.station").to_string() } else { ps.station.clone() }
    } else if ps.title.is_empty() {
        // The player is not running: the queue's entry it would resume.
        if let Some((title, sub)) = p.qrows.get(ps.index.min(p.qrows.len().saturating_sub(1))) {
            return (title.clone(), sub.clone());
        }
        t("plugin.music.status.idle").to_string()
    } else {
        ps.title.clone()
    };
    let sub = if ps.kind == "station" { if ps.stream_title.is_empty() { t("plugin.music.status.live").to_string() } else { ps.stream_title.clone() } } else { ps.artist.clone() };
    (title, sub)
}

fn repeat_icon(p: &Music) -> &'static str {
    if p.ps.repeat == "one" { "ui/repeat-one" } else { "ui/loop" }
}

fn control(cv: &mut Canvas, r: R, name: &str, color: lite_ui::tiny_skia::Color, hover: f32, size: f32) {
    widgets::highlight(cv, r, r.2 / 2.0, 0.10, hover);
    icon::draw(cv, name, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, size, color);
}

fn play_button(cv: &mut Canvas, r: R, playing: bool, hover: f32) {
    let th = theme::current();
    let acc = th.color("palette.accent");
    fill_circle(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, r.2 / 2.0, acc);
    if hover > 0.0 {
        fill_circle(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, r.2 / 2.0, with_alpha(th.color("palette.panel"), 0.12 * hover));
    }
    icon::draw(cv, if playing { "ui/pause" } else { "ui/play" }, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, (r.2 * 0.42).round(), th.color("palette.panel"));
}

fn push_controls(parts: &Parts, hits: &mut Vec<(R, Hit)>) {
    hits.push((parts.titles, Hit::P(PHit::Open)));
    hits.push((parts.art, Hit::P(PHit::Open)));
    hits.push((parts.play, Hit::P(PHit::Play)));
    hits.push((parts.next, Hit::P(PHit::Next)));
    for (r, h) in [(parts.prev, PHit::Prev), (parts.shuffle, PHit::Shuffle), (parts.repeat, PHit::Repeat), (parts.fav, PHit::Favorite), (parts.mute, PHit::Mute), (parts.volume, PHit::Volume), (parts.queue, PHit::Queue), (parts.close, PHit::Close)] {
        if let Some(r) = r {
            hits.push((r, Hit::P(h)));
        }
    }
    if parts.seek_row.3 > 3.0 {
        hits.push((parts.seek_row, Hit::P(PHit::Seek)));
    }
}

fn paint_controls(p: &mut Music, cv: &mut Canvas, parts: &Parts) {
    let th = theme::current();
    let (fg, muted, acc) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
    let fx = &p.fx;
    let hv = |h| fx.get(Hit::P(h));
    let station = p.ps.kind == "station";
    play_button(cv, parts.play, p.ps.playing() || p.ps.state == "loading", hv(PHit::Play));
    let dim = with_alpha(muted, 0.4);
    if let Some(r) = parts.prev {
        control(cv, r, "ui/skip-previous", if station { dim } else { fg }, hv(PHit::Prev), (r.2 * 0.5).round());
    }
    control(cv, parts.next, "ui/skip-next", if station { dim } else { fg }, hv(PHit::Next), (parts.next.2 * 0.5).round());
    if let Some(r) = parts.shuffle {
        control(cv, r, "ui/shuffle", if p.ps.shuffle { acc } else { muted }, hv(PHit::Shuffle), (r.2 * 0.48).round());
    }
    if let Some(r) = parts.repeat {
        control(cv, r, repeat_icon(p), if p.ps.repeat != "off" && !p.ps.repeat.is_empty() { acc } else { muted }, hv(PHit::Repeat), (r.2 * 0.48).round());
    }
    if let Some(r) = parts.fav {
        let on = if station { p.fav_stations.contains(&p.ps.stationuuid) } else { p.ps.favorite };
        control(cv, r, "ui/star", if on { acc } else { muted }, hv(PHit::Favorite), 17.0);
    }
    if let Some(r) = parts.mute {
        control(cv, r, "ui/volume", if p.ps.muted { dim } else { muted }, hv(PHit::Mute), 17.0);
        if p.ps.muted {
            fill_rect(cv, r.0 + 9.0, r.1 + r.3 / 2.0 - 1.0, r.2 - 18.0, 2.0, muted);
        }
    }
    if let Some(r) = parts.volume {
        let v = if p.ps.muted { 0.0 } else { p.ps.volume as f32 / 100.0 };
        widgets::slider(cv, r.0 + 8.0, r.0 + r.2 - 8.0, r.1 + r.3 / 2.0, v, matches!(p.drag, Some(Drag::Volume)) || hv(PHit::Volume) > 0.0);
    }
    if let Some(r) = parts.close {
        control(cv, r, "ui/chevron-down", fg, hv(PHit::Close), 20.0);
    }
    if let Some(r) = parts.queue {
        control(cv, r, "ui/list-ordered", if p.queue_open { acc } else { fg }, hv(PHit::Queue), 19.0);
    }
    paint_progress(p, cv, parts);
}

fn paint_progress(p: &mut Music, cv: &mut Canvas, parts: &Parts) {
    let th = theme::current();
    let muted = th.color("palette.muted");
    let s = parts.seek;
    if !cv.visible(parts.seek_row.0 - 70.0, parts.seek_row.1 - 10.0, parts.seek_row.2 + 140.0, parts.seek_row.3 + 30.0) {
        return;
    }
    if p.ps.live {
        if s.3 > 3.0 {
            fill_rrect(cv, s.0, s.1, s.2, s.3, s.3 / 2.0, th.color("control.separator"));
        }
        if let Some((l, _, y)) = parts.times {
            fill_circle(cv, l - 40.0, y - 4.0, 4.0, th.color("palette.danger"));
            p.text.draw_right(cv, t("plugin.music.status.live"), l, y.round(), 12.0, Weight::Medium, muted);
        }
        return;
    }
    let frac = fraction(p);
    if s.3 <= 3.0 {
        media::progress_line(cv, s, frac);
    } else {
        widgets::slider(cv, s.0, s.0 + s.2, s.1 + s.3 / 2.0, frac, true);
    }
    if let Some((l, r, y)) = parts.times {
        let pos = if p.ps.duration > 0.0 { frac as f64 * p.ps.duration } else { p.ps.position_now() };
        let now_open = p.now_open;
        if now_open {
            p.text.draw(cv, &clock(pos), l, y.round(), 12.0, Weight::Regular, muted);
            if p.ps.duration > 0.0 {
                p.text.draw_right(cv, &clock(p.ps.duration), r, y.round(), 12.0, Weight::Regular, muted);
            }
        } else {
            p.text.draw_right(cv, &clock(pos), l, y.round(), 12.0, Weight::Regular, muted);
            if p.ps.duration > 0.0 {
                p.text.draw(cv, &clock(p.ps.duration), r, y.round(), 12.0, Weight::Regular, muted);
            }
        }
    }
}

pub fn paint_player(p: &mut Music, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>, want: &mut Vec<Key>) {
    let r = p.lay.player;
    if r.3 < 1.0 {
        return;
    }
    let parts = bar_parts(p);
    push_controls(&parts, hits);
    if !cv.visible(r.0, r.1, r.2, r.3) {
        // Still ask for the cover.
        let _ = cover(&mut p.covers, want, &p.ps.cover.clone(), parts.art.2, Shape::Square);
        return;
    }
    let th = theme::current();
    fill_rect(cv, r.0, r.1, r.2, r.3, th.color("palette.panel"));
    fill_rect(cv, r.0, r.1, r.2, 1.0, th.color("control.separator"));
    let url = p.ps.cover.clone();
    let art = cover(&mut p.covers, want, &url, parts.art.2, Shape::Square);
    let icon_name = if p.ps.kind == "station" { "ui/broadcast" } else { "ui/music" };
    media::artwork(cv, parts.art, art.as_deref(), icon_name, Shape::Square);
    let (title, sub) = title_and_sub(p);
    let tx = parts.art.0 + parts.art.2 + 12.0;
    let room = (parts.titles.0 + parts.titles.2 - tx - 8.0).max(20.0);
    let cy = parts.art.1 + parts.art.3 / 2.0;
    let hover = p.fx.get(Hit::P(PHit::Open));
    p.text.draw_fit(cv, &title, tx, (cy - 3.0).round(), 13.5, Weight::Medium, if hover > 0.5 { th.color("palette.accent") } else { th.color("palette.text") }, room);
    p.text.draw_fit(cv, &sub, tx, (cy + 15.0).round(), 12.0, Weight::Regular, th.color("palette.muted"), room);
    paint_controls(p, cv, &parts);
}

pub fn paint_now(p: &mut Music, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>, want: &mut Vec<Key>) {
    let parts = now_parts(p);
    push_controls(&parts, hits);
    let th = theme::current();
    let url = p.ps.cover.clone();
    let art = cover(&mut p.covers, want, &url, parts.art.2, Shape::Square);
    let icon_name = if p.ps.kind == "station" { "ui/broadcast" } else { "ui/music" };
    media::artwork(cv, parts.art, art.as_deref(), icon_name, Shape::Square);
    let (title, sub) = title_and_sub(p);
    let cx = p.w / 2.0;
    let tt = p.text.fit(&title, 20.0, Weight::Medium, parts.titles.2);
    p.text.draw_center(cv, &tt, cx, (parts.titles.1 + 22.0).round(), 20.0, Weight::Medium, th.color("palette.text"));
    let mut line = sub;
    if p.ps.kind != "station" && !p.ps.album.is_empty() {
        line = if line.is_empty() { p.ps.album.clone() } else { format!("{line} · {}", p.ps.album) };
    }
    let ss = p.text.fit(&line, 13.5, Weight::Regular, parts.titles.2);
    p.text.draw_center(cv, &ss, cx, (parts.titles.1 + 46.0).round(), 13.5, Weight::Regular, th.color("palette.muted"));
    paint_controls(p, cv, &parts);
}

// ---------- the queue ----------

/// Reads the queue's titles when the queue changed, and sizes its scroll.
pub fn layout_queue(p: &mut Music) {
    if p.qrows_gen != Some(p.queue.gen) {
        p.qrows_gen = Some(p.queue.gen);
        let ids: Vec<String> = p.queue.items.iter().filter(|e| !e.id.is_empty()).map(|e| e.id.clone()).collect();
        let tracks = if ids.is_empty() { Vec::new() } else { library::tracks(&p.db, USER, &TrackFilter { ids: Some(ids.join(",")), limit: Some(5000), ..Default::default() }).unwrap_or_default() };
        let by_id: std::collections::HashMap<&str, &library::Track> = tracks.iter().map(|t| (t.id.as_str(), t)).collect();
        p.qrows = p
            .queue
            .items
            .iter()
            .map(|e| match by_id.get(e.id.as_str()) {
                Some(t) => (if t.title.is_empty() { std::path::Path::new(&t.path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default() } else { t.title.clone() }, t.artist.clone()),
                None => (if e.title.is_empty() { e.url.clone() } else { e.title.clone() }, e.artist.clone()),
            })
            .collect();
    }
    let q = p.lay.queue;
    p.qscroll.layout(p.qrows.len() as f32 * QROW + 8.0, (q.3 - QHEAD).max(0.0));
}

pub fn queue_rows_area(p: &Music) -> R {
    let q = p.lay.queue;
    (q.0, q.1 + QHEAD, q.2, (q.3 - QHEAD).max(0.0))
}

pub fn paint_queue(p: &mut Music, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    let q = p.lay.queue;
    if q.2 < 1.0 {
        return;
    }
    let th = theme::current();
    let (fg, muted, acc) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
    hits.push((q, Hit::Modal));
    let close = (q.0 + q.2 - 44.0, q.1 + 6.0, 36.0, 36.0);
    let clear_w = Button::new(t("plugin.music.queue.clear"), ButtonKind::Secondary).width(&p.text);
    let clear = (close.0 - 6.0 - clear_w, q.1 + 6.0, clear_w, 36.0);
    hits.push((close, Hit::QClose));
    if !p.qrows.is_empty() {
        hits.push((clear, Hit::QClear));
    }
    let area = queue_rows_area(p);
    let off = p.qscroll.offset();
    let first = (off / QROW).floor().max(0.0) as usize;
    let last = (((off + area.3) / QROW).ceil() as usize).min(p.qrows.len());
    for i in first..last {
        let r = (area.0 + 6.0, area.1 + i as f32 * QROW - off, area.2 - 12.0, QROW);
        if let Some(c) = crate::view::intersect(r, area) {
            hits.push((c, Hit::QRow(i as u32)));
        }
        let x = (r.0 + r.2 - 36.0, r.1 + 7.0, 34.0, 34.0);
        if let Some(c) = crate::view::intersect(x, area) {
            hits.push((c, Hit::QRemove(i as u32)));
        }
    }
    if !cv.visible(q.0, q.1, q.2, q.3) {
        return;
    }
    fill_rect(cv, q.0, q.1, q.2, q.3, th.color("palette.panel"));
    if !p.lay.compact {
        fill_rect(cv, q.0, q.1, 1.0, q.3, th.color("control.separator"));
    }
    p.text.draw_fit(cv, t("plugin.music.queue.title"), q.0 + 16.0, (q.1 + 30.0).round(), 16.0, Weight::Medium, fg, clear.0 - q.0 - 24.0);
    if !p.qrows.is_empty() {
        Button::new(t("plugin.music.queue.clear"), ButtonKind::Secondary).paint(cv, &mut p.text, clear, p.fx.get(Hit::QClear));
    }
    control(cv, close, "ui/close", fg, p.fx.get(Hit::QClose), 16.0);
    if p.qrows.is_empty() {
        let tt = p.text.fit(t("plugin.music.queue.empty"), 13.0, Weight::Regular, q.2 - 24.0);
        p.text.draw_center(cv, &tt, q.0 + q.2 / 2.0, q.1 + QHEAD + 40.0, 13.0, Weight::Regular, muted);
        return;
    }
    let current = if p.ps.kind == "station" { usize::MAX } else { p.ps.index };
    let rows = &p.qrows;
    let fx = &p.fx;
    let text = &mut p.text;
    lite_ui::canvas::clipped(cv, area, |cv| {
        for (i, (title, sub)) in rows.iter().enumerate().take(last).skip(first) {
            let r = (area.0 + 6.0, area.1 + i as f32 * QROW - off, area.2 - 12.0, QROW);
            let on = i == current;
            if on {
                fill_rrect(cv, r.0, r.1 + 2.0, r.2, r.3 - 4.0, 8.0, lite_ui::data::selected_fill());
            } else {
                lite_ui::data::row_hover(cv, (r.0, r.1 + 2.0, r.2, r.3 - 4.0), fx.get(Hit::QRow(i as u32)));
            }
            let cy = r.1 + r.3 / 2.0;
            let room = r.2 - 56.0;
            text.draw_fit(cv, title, r.0 + 12.0, (cy - 3.0).round(), 13.0, Weight::Medium, if on { acc } else { fg }, room);
            text.draw_fit(cv, sub, r.0 + 12.0, (cy + 14.0).round(), 11.5, Weight::Regular, muted, room);
            let x = (r.0 + r.2 - 36.0, r.1 + 7.0, 34.0, 34.0);
            widgets::highlight(cv, x, 17.0, 0.10, fx.get(Hit::QRemove(i as u32)));
            icon::draw(cv, "ui/close", x.0 + 17.0, x.1 + 17.0, 13.0, muted);
        }
    });
    let _ = baseline;
}
