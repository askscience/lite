//! The player's faces in the window: the bar at the bottom (`lite_ui::playerbar`), the
//! page of what plays, the volume over its button and the queue at the right.
//!
//! The position moves on its own from the last published state
//! (`PlayerState::position_now`), so playing costs one small repaint of the
//! progress line every quarter second (`progress_areas`) and no message from
//! the player; paused, nothing is repainted.

use lite_music_core::library::{self, TrackFilter};
use lite_ui::button::{IconButton, ICON, KEY, KEY_SMALL};
use lite_ui::canvas::fill_circle;
use lite_ui::geom::R;
use lite_ui::media::{self, Shape};
use lite_ui::playerbar::{self, PlayerBar, Playing};
use lite_ui::{card, head, overlay, parts, theme, top, widgets, Canvas, Weight};

use crate::covers::Key;
use crate::model::clock;
use crate::view::cover;
use crate::{t, Act, Drag, Hit, Music, PHit, USER};

pub const HEIGHT: f32 = playerbar::H;
/// The queue's title starts under the top of the window.
const QHEAD: f32 = top::H + 44.0;

fn qrow() -> f32 {
    theme::line(parts::ROW_TWO)
}

/// Where the parts of the page of what plays are.
#[derive(Default, Debug, Clone)]
pub struct Parts {
    pub art: R,
    pub titles: R,
    pub play: R,
    pub prev: R,
    pub next: R,
    pub shuffle: R,
    pub repeat: R,
    pub fav: R,
    pub mute: R,
    pub volume: R,
    /// The progress track (x0, y, width, height) and the row repainted with it.
    pub seek: R,
    pub seek_row: R,
    /// Where the elapsed and total times are drawn (left, right edges, baseline).
    pub times: (f32, f32, f32),
}

fn sq(cx: f32, cy: f32, s: f32) -> R {
    (cx - s / 2.0, cy - s / 2.0, s, s)
}

/// The longest the time gets, and the time as it is now.
fn times(p: &Music) -> (String, String) {
    if p.ps.live {
        let l = t("plugin.music.status.live").to_string();
        return (l.clone(), l);
    }
    let d = p.ps.duration;
    let pos = if d > 0.0 { fraction(p) as f64 * d } else { p.ps.position_now() };
    let with = |x: f64| if d > 0.0 { format!("{} / {}", clock(x), clock(d)) } else { clock(x) };
    (with(d), with(pos))
}

/// Lays the bar out in `Lay::player`.
pub fn layout_bar(p: &mut Music) {
    let (long, _) = times(p);
    p.bar = if p.lay.player.3 > 0.0 { PlayerBar::place(&p.text, p.lay.player, &long, 0, 0, 2) } else { PlayerBar::default() };
}

/// The card over the volume button: itself, the mute button and the slider.
pub fn volume_parts(p: &Music) -> Option<(R, R, R)> {
    let at = p.bar.side.get(1).filter(|_| p.vol_open && !p.now_open)?;
    // Over the bar, not on it.
    let at = (at.0, p.lay.player.1, at.2, at.3);
    let c = overlay::popover(at, 236.0, 54.0, (p.w, p.lay.player.1));
    let cy = c.1 + c.3 / 2.0;
    Some((c, sq(c.0 + 28.0, cy, ICON), (c.0 + 48.0, cy - 14.0, c.2 - 62.0, 28.0)))
}

/// The slider of the volume that shows, if any.
pub fn volume_rect(p: &Music) -> Option<R> {
    if p.now_open { Some(now_parts(p).volume) } else { volume_parts(p).map(|v| v.2) }
}

pub fn now_parts(p: &Music) -> Parts {
    let (w, h) = (p.w, p.h);
    let side = (w - 48.0).min(h - 340.0).clamp(110.0, 420.0);
    // What is left over a tall window stands half over and half under it all.
    let free = (h - (top::H + 6.0 + side + 270.0)).max(0.0);
    let art = ((w - side) / 2.0, top::H + 6.0 + free / 2.0, side, side);
    let mut y = art.1 + side + 22.0;
    let titles = (24.0, y, w - 48.0, 56.0);
    y += 74.0;
    let track_w = (w - 48.0).min(520.0);
    let sx = (w - track_w) / 2.0;
    let seek = (sx, y, track_w, 4.0);
    let seek_row = (sx - 4.0, y - 10.0, track_w + 8.0, 40.0);
    let times = (sx, sx + track_w, y + 26.0);
    y += 64.0;
    let cx = w / 2.0;
    let (prev, next) = (sq(cx - 62.0, y, KEY_SMALL), sq(cx + 62.0, y, KEY_SMALL));
    let (shuffle, repeat) = (sq(cx - 118.0, y, KEY_SMALL), sq(cx + 118.0, y, KEY_SMALL));
    let play = sq(cx, y, KEY);
    y += 54.0;
    let vw = track_w.min(300.0);
    let vx = (w - vw) / 2.0;
    Parts {
        art,
        titles,
        play,
        prev,
        next,
        shuffle,
        repeat,
        fav: sq(vx + ICON / 2.0, y, ICON),
        mute: sq(vx + ICON * 1.5 + 6.0, y, ICON),
        volume: (vx + 2.0 * ICON + 8.0, y - 14.0, vw - 2.0 * ICON - 8.0, 28.0),
        seek,
        seek_row,
        times,
    }
}

/// What a quarter-second repaint covers while playing.
pub fn progress_areas(p: &Music) -> Vec<R> {
    if p.w < 1.0 || !p.has_player() || p.ps.live {
        return Vec::new();
    }
    if !p.now_open {
        return p.bar.progress_areas().collect();
    }
    vec![lite_ui::geom::inflate(now_parts(p).seek_row, 6.0)]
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

fn fallback(p: &Music) -> &'static str {
    if p.ps.kind == "station" { "ui/broadcast" } else { "ui/music" }
}

fn is_playing(p: &Music) -> bool {
    p.ps.playing() || p.ps.state == "loading"
}

pub fn paint_player(p: &mut Music, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>, want: &mut Vec<Key>) {
    if p.lay.player.3 < 1.0 {
        return;
    }
    let b = p.bar.clone();
    let mut push = |r: R, h| hits.push((r, Hit::P(h)));
    push(b.r, PHit::Ground);
    push(b.open, PHit::Open);
    push(b.seek, PHit::Seek);
    push(b.key, PHit::Play);
    push(b.next, PHit::Next);
    if let Some(r) = b.prev {
        push(r, PHit::Prev);
    }
    for (r, h) in b.side.iter().zip([PHit::Queue, PHit::Loud]) {
        push(*r, h);
    }
    let art = cover(&mut p.covers, want, &p.ps.cover.clone(), playerbar::ART, Shape::Square);
    let a = b.area();
    if !cv.visible(a.0, a.1, a.2, a.3) {
        return;
    }
    let (title, artist) = title_and_sub(p);
    let (_, time) = times(p);
    let frac = if p.ps.live { 0.0 } else { fraction(p) };
    let fx = &p.fx;
    let hv = |h| fx.get(Hit::P(h));
    let what = Playing { art: art.as_deref(), icon: fallback(p), title: &title, artist: &artist, time: &time, frac, playing: is_playing(p) };
    b.paint(cv, &mut p.text, &what, [hv(PHit::Prev), hv(PHit::Play), hv(PHit::Next)]);
    if let [queue, volume] = b.side[..] {
        IconButton::new("ui/list").active(p.queue_open).paint(cv, queue, hv(PHit::Queue));
        IconButton::new(volume_icon(p)).active(p.vol_open).paint(cv, volume, hv(PHit::Loud));
    }
}

fn volume_icon(p: &Music) -> &'static str {
    if p.ps.muted { "hud/volume-muted" } else { "ui/volume" }
}

fn paint_level(p: &Music, cv: &mut Canvas, mute: R, slider: R) {
    let hv = |h| p.fx.get(Hit::P(h));
    IconButton::new(volume_icon(p)).paint(cv, mute, hv(PHit::Mute));
    let v = if p.ps.muted { 0.0 } else { p.ps.volume as f32 / 100.0 };
    widgets::slider(cv, slider.0 + 8.0, slider.0 + slider.2 - 8.0, slider.1 + slider.3 / 2.0, v, matches!(p.drag, Some(Drag::Volume)) || hv(PHit::Volume) > 0.0);
}

/// The volume, over its button in the bar.
pub fn paint_volume(p: &mut Music, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    let Some((c, mute, slider)) = volume_parts(p) else { return };
    hits.extend([(c, Hit::P(PHit::Ground)), (mute, Hit::P(PHit::Mute)), (slider, Hit::P(PHit::Volume))]);
    card::panel(cv, c);
    paint_level(p, cv, mute, slider);
}

/// The page of what plays, under the window's top.
pub fn paint_now(p: &mut Music, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>, want: &mut Vec<Key>) {
    let q = now_parts(p);
    for (r, h) in [(q.play, PHit::Play), (q.prev, PHit::Prev), (q.next, PHit::Next), (q.shuffle, PHit::Shuffle), (q.repeat, PHit::Repeat), (q.fav, PHit::Favorite), (q.mute, PHit::Mute), (q.volume, PHit::Volume), (q.seek_row, PHit::Seek)] {
        hits.push((r, Hit::P(h)));
    }
    head::tone_down(cv, (0.0, 0.0, p.w, p.h * 0.7));
    let art = cover(&mut p.covers, want, &p.ps.cover.clone(), q.art.2, Shape::Square);
    media::artwork(cv, q.art, art.as_deref(), fallback(p), Shape::Square);
    let th = theme::current();
    let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
    let (title, mut line) = title_and_sub(p);
    if p.ps.kind != "station" && !p.ps.album.is_empty() {
        line = if line.is_empty() { p.ps.album.clone() } else { format!("{line} \u{b7} {}", p.ps.album) };
    }
    let cx = p.w / 2.0;
    let tt = p.text.fit(&title, 24.0, Weight::Bold, q.titles.2);
    p.text.draw_center(cv, &tt, cx, (q.titles.1 + 24.0).round(), 24.0, Weight::Bold, fg);
    let ss = p.text.fit(&line, 14.0, Weight::Regular, q.titles.2);
    p.text.draw_center(cv, &ss, cx, (q.titles.1 + 50.0).round(), 14.0, Weight::Regular, muted);

    let hv = |h| p.fx.get(Hit::P(h));
    let station = p.ps.kind == "station";
    IconButton::play(is_playing(p)).paint(cv, q.play, hv(PHit::Play));
    IconButton::new("ui/skip-previous").size(24.0).disabled(station).paint(cv, q.prev, hv(PHit::Prev));
    IconButton::new("ui/skip-next").size(24.0).disabled(station).paint(cv, q.next, hv(PHit::Next));
    IconButton::new("ui/shuffle").active(p.ps.shuffle).paint(cv, q.shuffle, hv(PHit::Shuffle));
    IconButton::new(repeat_icon(p)).active(p.ps.repeat != "off" && !p.ps.repeat.is_empty()).paint(cv, q.repeat, hv(PHit::Repeat));
    let on = if station { p.fav_stations.contains(&p.ps.stationuuid) } else { p.ps.favorite };
    IconButton::new("ui/heart").active(on).paint(cv, q.fav, hv(PHit::Favorite));
    paint_level(p, cv, q.mute, q.volume);

    // How far it is.
    let (s, (l, r, y)) = (q.seek, q.times);
    if p.ps.live {
        fill_circle(cv, cx - 30.0, s.1 + 2.0, 4.0, th.color("palette.danger"));
        p.text.draw(cv, t("plugin.music.status.live"), cx - 20.0, s.1 + 6.0, 12.5, Weight::Medium, muted);
        return;
    }
    let frac = fraction(p);
    widgets::slider(cv, s.0, s.0 + s.2, s.1 + s.3 / 2.0, frac, true);
    let pos = if p.ps.duration > 0.0 { frac as f64 * p.ps.duration } else { p.ps.position_now() };
    p.text.draw(cv, &clock(pos), l, y.round(), 12.5, Weight::Regular, muted);
    if p.ps.duration > 0.0 {
        p.text.draw_right(cv, &clock(p.ps.duration), r, y.round(), 12.5, Weight::Regular, muted);
    }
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
    p.qscroll.layout(p.qrows.len() as f32 * qrow() + 8.0, (q.3 - QHEAD).max(0.0));
}

pub fn queue_rows_area(p: &Music) -> R {
    let q = p.lay.queue;
    (q.0, q.1 + QHEAD, q.2, (q.3 - QHEAD).max(0.0))
}

/// Queue row `i` on screen, and its remove button.
fn queue_row(p: &Music, i: usize) -> (R, R) {
    let (a, h) = (queue_rows_area(p), qrow());
    let r = (a.0 + parts::SIDE_PAD, a.1 + i as f32 * h - p.qscroll.offset(), a.2 - 2.0 * parts::SIDE_PAD, h);
    (r, (r.0 + r.2 - ICON - 6.0, r.1 + (h - ICON) / 2.0, ICON, ICON))
}

/// The queue, a column at the right (the whole page in a narrow window).
pub fn paint_queue(p: &mut Music, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
    let q = p.lay.queue;
    if q.2 < 1.0 {
        return;
    }
    let cy = top::H + 22.0;
    let close = sq(q.0 + q.2 - parts::SIDE_PAD - ICON / 2.0, cy, ICON);
    let clear = (close.0 - 4.0 - ICON, close.1, ICON, ICON);
    hits.push((q, Hit::Modal));
    hits.push((close, Hit::QClose));
    if !p.qrows.is_empty() {
        hits.push((clear, Hit::QClear));
    }
    let area = queue_rows_area(p);
    let off = p.qscroll.offset();
    let first = (off / qrow()).floor().max(0.0) as usize;
    let last = (((off + area.3) / qrow()).ceil() as usize).min(p.qrows.len());
    for i in first..last {
        let (r, x) = queue_row(p, i);
        for (r, h) in [(r, Hit::QRow(i as u32)), (x, Hit::QRemove(i as u32))] {
            hits.extend(crate::view::intersect(r, area).map(|c| (c, h)));
        }
    }
    if !cv.visible(q.0, q.1, q.2, q.3) {
        return;
    }
    let th = theme::current();
    if p.lay.compact {
        lite_ui::canvas::fill_rect(cv, q.0, q.1, q.2, q.3, th.color("palette.panel"));
        head::tone_down(cv, (q.0, q.1, q.2, q.3.min(280.0)));
    } else {
        // Whatever the page has there (its head's picture) stays on its side.
        lite_ui::canvas::fill_rect(cv, q.0, q.1, q.2, q.3, th.color("palette.panel"));
        parts::side_ground(cv, q);
    }
    media::heading(cv, &mut p.text, q.0 + 24.0, lite_ui::text::baseline(cy - 14.0, 28.0, media::HEADING), t("plugin.music.queue.title"), clear.0 - q.0 - 32.0);
    if !p.qrows.is_empty() {
        lite_ui::access::add(cv, clear, || lite_ui::access::Info::button(Act::QueueClear.label()));
        IconButton::new("ui/trash").paint(cv, clear, p.fx.get(Hit::QClear));
    }
    IconButton::new("ui/close").paint(cv, close, p.fx.get(Hit::QClose));
    if p.qrows.is_empty() {
        let tt = p.text.fit(t("plugin.music.queue.empty"), 14.0, Weight::Regular, q.2 - 24.0);
        p.text.draw_center(cv, &tt, q.0 + q.2 / 2.0, q.1 + QHEAD + 40.0, 14.0, Weight::Regular, th.color("palette.muted"));
        return;
    }
    let current = if p.ps.kind == "station" { usize::MAX } else { p.ps.index };
    let places: Vec<(R, R)> = (first..last).map(|i| queue_row(p, i)).collect();
    let (rows, fx, text) = (&p.qrows, &p.fx, &mut p.text);
    lite_ui::canvas::clipped(cv, area, |cv| {
        for ((i, (title, sub)), (r, x)) in rows.iter().enumerate().take(last).skip(first).zip(places) {
            let (on, rm) = (i == current, fx.get(Hit::QRemove(i as u32)));
            lite_ui::data::row_ground(cv, r, on, fx.get(Hit::QRow(i as u32)).max(rm));
            parts::row_text(cv, text, r, r.0 + parts::ROW_PAD, r.2 - parts::ROW_PAD - ICON - 12.0, title, sub, on);
            IconButton::new("ui/close").size(16.0).color(th.color("palette.muted")).paint(cv, x, rm);
        }
    });
    p.qscroll.paint_bar(cv, area);
}
