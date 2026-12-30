//! The timeline at the bottom of the editor and the stage above it: where
//! things are, how they look, and what a drag does.

use std::time::Instant;

use lite_capture_core::editor::preview::Ready;
use lite_capture_core::editor::project::{Clip, Project, Track};
use lite_ui::button::IconButton;
use lite_ui::canvas::{fill_rect, fill_rrect};
use lite_ui::color::{fade, rgba};
use lite_ui::feedback;
use lite_ui::imageview::{self, Quality};
use lite_ui::parts;
use lite_ui::tabs::{self, Tab};
use lite_ui::timeline::{self, snap_to, timecode, ClipLook, Edge, Seconds};
use lite_ui::{icon, inside, theme, video, Canvas, Text, Weight, R};
use serde_json::json;

use super::load::{Made, Want, STRIP};
use super::side::Side;
use super::{fits, linked, t, visual, After, Ed, Editor, Out, Tool, TOOLS};

/// From this width on the panel stands beside the picture.
pub const WIDE: f32 = 700.0;
const SIDE_W: f32 = 300.0;
const PAD: f32 = 10.0;
const TRANSPORT_H: f32 = 46.0;
/// From this width of the transport on the tools stand in it too.
const TOOLS_FROM: f32 = 560.0;
const TABS_H: f32 = 44.0;
const RULER_H: f32 = 24.0;
/// What a track is called: the names every new project has in the window's language, the
/// ones the person gave as they are.
pub(super) fn track_name(tr: &Track) -> &str {
    match (tr.id.as_str(), tr.name.as_str()) {
        ("v2", "Camera") => t("plugin.capture.camera.label"),
        ("o1", "Graphics") => t("lite.capture.track.graphics"),
        ("a1", "Voice") => t("lite.capture.service.voice"),
        ("a2", "Sound") => t("plugin.capture.audio.label"),
        ("c1", "Captions") => t("lite.capture.track.captions"),
        (id, "") => id,
        (_, name) => name,
    }
}

const HEAD_W: f32 = 200.0;
const HEAD_NARROW: f32 = 156.0;
const TOOL: f32 = 28.0;
/// The strip under the last track where a dropped media makes new ones.
const NEW_H: f32 = 34.0;
/// How far the pointer goes before a press becomes a drag.
const SLACK: f32 = 3.0;
/// How near an edge has to come to a point to snap to it, px.
const SNAP: f32 = 8.0;
/// The shortest length a trim leaves.
const SHORTEST: f64 = 0.05;

/// Where the parts of the editor are.
#[derive(Clone, Debug, Default)]
pub struct Lay {
    /// The panel and the timeline share one place.
    pub narrow: bool,
    /// On a widget with room for the tracks alone.
    pub bare: bool,
    /// The tools stand beside the transport.
    pub tools: bool,
    /// The room of the picture, and the picture in it.
    pub stage_box: R,
    pub stage: R,
    pub transport: R,
    pub time: R,
    pub range: R,
    pub buttons: Vec<(R, Ed)>,
    pub tabs: R,
    pub side: R,
    pub tl: R,
    pub ruler: R,
    pub heads: R,
    pub lanes: R,
    /// The top of each track in the lanes' own coordinates, then their end.
    pub tops: Vec<f32>,
}

/// What an item of the timeline is: its place in the project's lists.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Clip(usize),
    Overlay(usize),
    Caption(usize),
}

#[derive(Clone, Debug)]
pub struct Item {
    pub id: String,
    pub kind: Kind,
    pub track: usize,
    pub a: f64,
    pub b: f64,
    pub label: String,
    pub ghost: bool,
    pub linked: bool,
}

/// What stands on the tracks of `p`.
pub fn items(p: &Project) -> Vec<Item> {
    let at = |id: &str| p.tracks.iter().position(|t| t.id == id);
    let mut v = Vec::with_capacity(p.clips.len() + p.overlays.len() + p.captions.len());
    for (i, c) in p.clips.iter().enumerate() {
        let Some(track) = at(&c.track) else { continue };
        let mut label = p.media(&c.media).map(|m| m.label.clone()).unwrap_or_default();
        if c.reverse {
            label.push_str(" \u{27f2}");
        }
        if c.hold > 0.0 {
            label.push_str(" \u{2744}");
        }
        if c.speed != 1.0 {
            label.push_str(&format!(" \u{00b7} {}\u{00d7}", c.speed));
        }
        v.push(Item { id: c.id.clone(), kind: Kind::Clip(i), track, a: c.at, b: c.end(), label, ghost: c.ghost, linked: linked(p, c) });
    }
    for (i, o) in p.overlays.iter().enumerate() {
        let Some(track) = at(&o.track) else { continue };
        let label = if o.name.is_empty() { t("plugin.capture.editor.graphic").to_string() } else { o.name.clone() };
        v.push(Item { id: o.id.clone(), kind: Kind::Overlay(i), track, a: o.at, b: o.at + o.dur, label, ghost: o.ghost, linked: false });
    }
    if let Some(track) = p.tracks.iter().position(|t| t.kind == "captions") {
        v.extend(p.captions.iter().enumerate().map(|(i, c)| Item { id: c.id.clone(), kind: Kind::Caption(i), track, a: c.at, b: c.at + c.dur, label: c.text.clone(), ghost: false, linked: false }));
    }
    v
}

pub fn track_h(kind: &str) -> f32 {
    match kind {
        "audio" => 48.0,
        "overlay" | "captions" => 34.0,
        _ => 56.0,
    }
}

/// The earliest start and the latest end a trim of `c` may reach.
pub fn reach(p: &Project, c: &Clip) -> (f64, f64) {
    let Some(m) = p.media(&c.media).filter(|m| m.info.kind != "image" && c.hold <= 0.0) else { return (0.0, f64::INFINITY) };
    let d = m.info.duration;
    let (before, after) = if c.reverse { (d - c.out, c.out) } else { (c.src_in, d - c.src_in) };
    ((c.at - before / c.speed).max(0.0), c.at + after / c.speed)
}

/// What the pointer holds.
#[derive(Clone, Debug)]
pub struct Drag {
    what: Hold,
    from: (f32, f32),
    at: (f32, f32),
    /// Past [`SLACK`].
    going: bool,
}

#[derive(Clone, Debug)]
enum Hold {
    /// The playhead.
    Head,
    /// An item, with the ones that go with it.
    Move { id: String, group: Vec<String>, track: usize, delta: f64 },
    Trim { id: String, edge: Edge, t: f64 },
    Slip { id: String, delta: f64 },
    Slide { id: String, delta: f64 },
    /// A media out of the panel.
    Media(String),
}

impl Drag {
    /// Whether it goes on when the project changes under it.
    pub fn keeps(&self) -> bool {
        matches!(self.what, Hold::Head | Hold::Media(_))
    }
}

impl Editor {
    // ---------- layout ----------

    pub(super) fn place_all(&mut self, text: &Text, body: R) {
        let (x, y, w, h) = body;
        let l = &mut self.lay;
        *l = Lay { narrow: w < WIDE, ..Lay::default() };
        let above;
        if w >= WIDE {
            let th = (h * 0.42).max(150.0).min((h - 170.0).max(80.0)).round();
            above = (x, y, w - SIDE_W, h - th);
            l.tl = (x, y + h - th, w, th);
            l.tabs = (x + w - SIDE_W + 14.0, y + 6.0, SIDE_W - 28.0, 32.0);
            l.side = (x + w - SIDE_W, y + TABS_H, SIDE_W, (h - th - TABS_H).max(0.0));
        } else {
            let sh = (h * 0.42).clamp(150.0, 320.0).min(h).round();
            above = (x, y, w, sh);
            l.tabs = (x + 14.0, y + sh + 5.0, w - 28.0, 32.0);
            let rest = (x, y + sh + TABS_H, w, (h - sh - TABS_H).max(0.0));
            if self.panel {
                l.side = rest;
            } else {
                l.tl = rest;
            }
        }
        l.transport = (above.0, above.1 + above.3 - TRANSPORT_H, above.2, TRANSPORT_H);
        l.stage_box = (above.0 + PAD, above.1 + 2.0, (above.2 - 2.0 * PAD).max(0.0), (above.3 - TRANSPORT_H - 2.0).max(0.0));
        l.stage = video::fit(l.stage_box, self.p.width, self.p.height);
        l.tools = above.2 >= TOOLS_FROM;
        self.place_transport(text);

        self.place_tracks(if w >= WIDE { HEAD_W } else { HEAD_NARROW }, RULER_H);
    }

    /// The timeline in its area: the names of the tracks `head` wide, a ruler.
    pub(super) fn place_tracks(&mut self, head: f32, ruler: f32) {
        let l = &mut self.lay;
        l.ruler = (l.tl.0 + head, l.tl.1, (l.tl.2 - head).max(0.0), ruler.min(l.tl.3));
        let ly = l.tl.1 + l.ruler.3;
        l.heads = (l.tl.0, ly, head.min(l.tl.2), (l.tl.3 - l.ruler.3).max(0.0));
        l.lanes = (l.ruler.0, ly, l.ruler.2, l.heads.3);
        let mut top = 0.0;
        l.tops.push(top);
        // Without a ruler every track shows: they share the room.
        let all: f32 = self.p.tracks.iter().map(|tr| track_h(&tr.kind)).sum();
        let k = if l.bare { (l.lanes.3 / all.max(1.0)).clamp(0.5, 1.1) } else { 1.0 };
        for tr in &self.p.tracks {
            top += (track_h(&tr.kind) * k).round();
            l.tops.push(top);
        }
        self.sy.layout(if l.bare { top - 2.0 } else { top + NEW_H }, l.lanes.3);
        if (self.fit || l.bare) && l.lanes.2 > 1.0 {
            (self.fit, self.sx) = (false, 0.0);
            self.scale = Seconds::fit(self.p.duration(), l.lanes.2 - if l.bare { 2.0 } else { 24.0 });
        }
        self.sx = self.sx.min(self.furthest());
    }

    fn place_transport(&mut self, text: &Text) {
        let label = self.range_label();
        let l = &mut self.lay;
        let (r, tools) = (l.transport, l.tools);
        let cy = r.1 + r.3 / 2.0;
        let s = TOOL + 4.0;
        let mut x = r.0 + PAD;
        let mut put = |x: &mut f32, k: Ed| {
            l.buttons.push(((*x, cy - s / 2.0, s, s), k));
            *x += s + 2.0;
        };
        for k in [Ed::Prev, Ed::Play, Ed::Next] {
            put(&mut x, k);
        }
        let time_w = 74.0;
        l.time = (x + 6.0, r.1, time_w, r.3);
        x += time_w + 12.0;
        for k in [Ed::MarkIn, Ed::MarkOut] {
            put(&mut x, k);
        }
        let mut end = r.0 + r.2 - PAD - s;
        put(&mut end.clone(), Ed::Fit);
        if tools {
            end -= 7.0 * (s + 2.0) + 12.0;
            let mut x = end;
            for k in TOOLS.map(|(tool, ..)| Ed::Tool(tool)).into_iter().chain([Ed::Snap]) {
                put(&mut x, k);
            }
        }
        if let Some(label) = label {
            let w = text.width(&label, 12.0, Weight::Regular).min((end - x - s - 14.0).max(0.0));
            l.range = (x + 6.0, r.1, w, r.3);
            let mut x = x + 6.0 + w + 4.0;
            put(&mut x, Ed::ClearRange);
        }
    }

    fn furthest(&self) -> f32 {
        // Room after the end, to drop things there.
        (self.scale.x(self.p.duration()) + self.lay.lanes.2 * 0.5 - self.lay.lanes.2).max(0.0)
    }

    pub(super) fn x_of(&self, t: f64) -> f32 {
        self.lay.lanes.0 + self.scale.x(t) - self.sx
    }

    fn time_at(&self, x: f32) -> f64 {
        self.scale.at((x - self.lay.lanes.0 + self.sx).max(0.0))
    }

    fn head_rect(&self, t: f64) -> R {
        // The knob on the ruler is wider than the line.
        let r = timeline::playhead_rect(self.x_of(t), self.lay.tl.1, self.lay.tl.3);
        (r.0 - 5.0, r.1, r.2 + 10.0, r.3)
    }

    /// The playhead went from `before` to where it is: what to repaint. While
    /// playing the timeline turns its page.
    pub(super) fn playhead_moved(&mut self, before: f64) {
        let now = self.player.time();
        self.out.push(Out::Area(self.lay.time));
        if self.lay.lanes.2 < 1.0 {
            return;
        }
        let x = self.scale.x(now) - self.sx;
        if (x < 0.0 || x > self.lay.lanes.2 - 8.0) && self.drag.is_none() {
            self.sx = (self.scale.x(now) - if self.player.playing() { 40.0 } else { self.lay.lanes.2 / 2.0 }).max(0.0);
            self.out.push(Out::Area(self.lay.tl));
            return;
        }
        for t in [before, now] {
            self.out.push(Out::Area(self.head_rect(t)));
        }
    }

    pub(super) fn zoom(&mut self, by: f32, x: f32) {
        let at = (x - self.lay.lanes.0).clamp(0.0, self.lay.lanes.2);
        self.sx = self.scale.zoom(self.scale.pps * by, at, self.sx);
        self.out.push(Out::Area(self.lay.tl));
    }

    pub fn wheel(&mut self, dy: f32, x: f32, y: f32) {
        if inside(self.lay.side, x, y) {
            // A long text scrolls first.
            if let Some(Ed::Write(f)) = self.col.hit(x, y) {
                if self.fields.area(f).scroll_by(dy) {
                    return self.out.push(Out::Area(self.lay.side));
                }
            }
            if self.col.scroll.by(dy) {
                self.out.push(Out::Area(self.lay.side));
            }
        } else if inside(self.lay.tl, x, y) {
            if self.mods.ctrl {
                return self.zoom((-dy * 0.004).exp(), x);
            }
            // Tracks scroll over their heads, time over the lanes.
            if x < self.lay.lanes.0 || (self.mods.alt && self.sy.scrolls()) {
                if self.sy.by(dy) {
                    self.out.push(Out::Area(self.lay.tl));
                }
                return;
            }
            let to = (self.sx + dy).clamp(0.0, self.furthest());
            if to != self.sx {
                self.sx = to;
                self.out.push(Out::Area(self.lay.tl));
            }
        }
    }

    // ---------- finding things ----------

    fn lane_rect(&self, track: usize, a: f64, b: f64) -> R {
        let (x0, x1) = (self.x_of(a), self.x_of(b));
        let top = self.lay.lanes.1 + self.lay.tops[track] - self.sy.offset();
        (x0, top + 2.0, (x1 - x0).max(3.0), self.lay.tops[track + 1] - self.lay.tops[track] - 4.0)
    }

    /// The track at a height of the window, `Some(None)` under the last one.
    fn track_at(&self, y: f32) -> Option<Option<usize>> {
        let l = &self.lay;
        if y < l.lanes.1 || y >= l.lanes.1 + l.lanes.3 {
            return None;
        }
        let c = y - l.lanes.1 + self.sy.offset();
        Some((0..self.p.tracks.len()).find(|&i| c < l.tops[i + 1]))
    }

    fn head_tools(&self, i: usize) -> Vec<(R, Ed)> {
        let l = &self.lay;
        if l.bare {
            return Vec::new();
        }
        let k = i as u8;
        let tr = &self.p.tracks[i];
        let list: &[Ed] = match tr.kind.as_str() {
            "audio" => &[Ed::Lock(k), Ed::Solo(k), Ed::Mute(k)],
            "captions" => &[],
            _ => &[Ed::Lock(k), Ed::Hide(k)],
        };
        let cy = l.heads.1 + (l.tops[i] + l.tops[i + 1]) / 2.0 - self.sy.offset();
        let s = if l.heads.2 < HEAD_W { 24.0 } else { TOOL };
        let mut v: Vec<(R, Ed)> = list.iter().enumerate().map(|(n, e)| ((l.heads.0 + l.heads.2 - 4.0 - s * (n + 1) as f32, cy - s / 2.0, s, s), *e)).collect();
        if matches!(tr.kind.as_str(), "video" | "audio") {
            v.push(((l.heads.0 + 4.0, cy - s / 2.0, s, s), Ed::Target(k)));
        }
        v
    }

    fn head_row(&self, i: usize) -> R {
        let l = &self.lay;
        (l.heads.0, l.heads.1 + l.tops[i] - self.sy.offset(), l.heads.2, l.tops[i + 1] - l.tops[i])
    }

    pub(super) fn item_at(&self, x: f32, y: f32) -> Option<usize> {
        if !inside(self.lay.lanes, x, y) {
            return None;
        }
        // The topmost of what overlaps: the last painted.
        self.items.iter().rposition(|i| inside(self.lane_rect(i.track, i.a, i.b), x, y))
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Ed> {
        let l = &self.lay;
        if let Some((_, k)) = l.buttons.iter().find(|(r, _)| inside(*r, x, y)) {
            return Some(*k);
        }
        let n = self.sides().len();
        if let Some(i) = (0..n).filter(|_| l.tabs.2 > 0.0).find(|&i| inside(tabs::rect(l.tabs, n, i), x, y)) {
            return Some(self.sides()[i].0);
        }
        if inside(l.side, x, y) {
            return self.col.hit(x, y);
        }
        if inside(l.ruler, x, y) {
            return Some(Ed::Ruler);
        }
        if inside(l.heads, x, y) {
            let i = self.track_at(y)??;
            return Some(self.head_tools(i).into_iter().find(|(r, _)| inside(*r, x, y)).map_or(Ed::Head(i as u8), |(_, k)| k));
        }
        if inside(l.lanes, x, y) {
            return Some(self.item_at(x, y).map_or(Ed::Lanes, |i| Ed::Clip(i as u16)));
        }
        None
    }

    pub fn rect_of(&self, k: Ed) -> Option<R> {
        let l = &self.lay;
        match k {
            Ed::Clip(i) => self.items.get(i as usize).map(|i| self.lane_rect(i.track, i.a, i.b)),
            Ed::Head(i) if (i as usize) < self.p.tracks.len() => Some(self.head_row(i as usize)),
            Ed::Target(i) | Ed::Mute(i) | Ed::Solo(i) | Ed::Hide(i) | Ed::Lock(i) if (i as usize) < self.p.tracks.len() => self.head_tools(i as usize).into_iter().find(|(_, e)| *e == k).map(|(r, _)| r),
            // Nothing there lights up.
            Ed::Ruler | Ed::Lanes | Ed::Head(_) => None,
            _ => {
                let tabs = self.sides();
                let tab = tabs.iter().position(|(e, _)| *e == k).map(|i| tabs::rect(l.tabs, tabs.len(), i));
                l.buttons.iter().find(|(_, e)| *e == k).map(|(r, _)| *r).or(tab).or_else(|| self.col.rect_of(k))
            }
        }
    }

    // ---------- the pointer ----------

    pub fn dragging(&self) -> bool {
        self.drag.is_some() || self.held.is_some() || self.fields.focused().is_some_and(|a| a.dragging())
    }

    /// What goes with `id` when it moves: the rest of the selection and
    /// everything linked to it.
    fn group_of(&self, id: &str) -> Vec<String> {
        let mut v: Vec<String> = self.sel.clone();
        v.push(id.to_string());
        if !self.mods.alt {
            for i in 0..v.len() {
                if let Some(link) = self.clip(&v[i]).map(|c| c.link.clone()).filter(|l| !l.is_empty()) {
                    v.extend(self.p.clips.iter().filter(|c| c.link == link).map(|c| c.id.clone()));
                }
            }
        }
        v.sort_unstable();
        v.dedup();
        v.retain(|x| x != id);
        v
    }

    /// `t` as it snaps to the playhead, the edges of what does not move, the
    /// markers and the In and Out points.
    fn snapped(&self, t: f64, moving: &[String]) -> f64 {
        if !self.snap {
            return t;
        }
        let mut pts = vec![0.0, self.player.time()];
        for i in self.items.iter().filter(|i| !moving.contains(&i.id)) {
            pts.extend([i.a, i.b]);
        }
        pts.extend(self.p.markers.iter().map(|m| m.t));
        pts.extend([self.range.0, self.range.1].into_iter().flatten());
        snap_to(t, &pts, self.scale.at(SNAP))
    }

    fn locked(&self, i: &Item) -> bool {
        self.p.tracks[i.track].locked
    }

    /// A press on the timeline.
    pub(super) fn grab(&mut self, k: Ed, x: f32, y: f32) {
        let hold = match k {
            Ed::Clip(n) => {
                let Some(i) = self.items.get(n as usize).cloned() else { return };
                let is_clip = matches!(i.kind, Kind::Clip(_));
                if self.tool == Tool::Razor && is_clip {
                    let t = self.snapped(self.time_at(x), &[]);
                    let op = if self.mods.shift { json!({"op": "razor", "t": t}) } else { json!({"op": "split_clip", "clip": i.id, "t": t, "alone": self.mods.alt}) };
                    self.op(op);
                    return;
                }
                self.select_item(&i.id);
                if self.locked(&i) || self.lay.lanes.2 < 1.0 {
                    return;
                }
                let edge = timeline::edge_at(self.lane_rect(i.track, i.a, i.b), x);
                match (self.tool, edge) {
                    (Tool::Slip, _) if is_clip => Hold::Slip { id: i.id, delta: 0.0 },
                    (Tool::Slide, _) if is_clip => Hold::Slide { id: i.id, delta: 0.0 },
                    (_, Some(edge)) => Hold::Trim { t: if edge == Edge::Start { i.a } else { i.b }, id: i.id, edge },
                    _ => Hold::Move { group: self.group_of(&i.id), track: i.track, id: i.id, delta: 0.0 },
                }
            }
            Ed::Media(n) => {
                let Some(m) = self.p.media.get(n as usize) else { return };
                Hold::Media(m.id.clone())
            }
            _ => {
                if k == Ed::Lanes && !self.sel.is_empty() {
                    self.sel.clear();
                    self.out.push(Out::Panel);
                    self.out.push(Out::Area(self.lay.tl));
                }
                self.stop_back();
                self.seek(self.time_at(x));
                Hold::Head
            }
        };
        self.drag = Some(Drag { what: hold, from: (x, y), at: (x, y), going: false });
    }

    /// Selects `id`; with Ctrl or Shift it joins the selection or leaves it.
    fn select_item(&mut self, id: &str) {
        let there = self.sel.iter().position(|s| s == id);
        if self.mods.ctrl || self.mods.shift {
            match there {
                Some(i) => {
                    self.sel.remove(i);
                }
                None => self.sel.push(id.into()),
            }
        } else if there.is_none() {
            self.sel = vec![id.into()];
        } else if self.sel.last().is_some_and(|l| l != id) {
            // The panel shows the last one touched.
            self.sel.retain(|s| s != id);
            self.sel.push(id.into());
        } else {
            return;
        }
        self.side = Side::Clip;
        self.out.push(Out::Panel);
        self.out.push(Out::Area(self.lay.tl));
        self.out.push(Out::Area(self.lay.tabs));
    }

    pub fn motion(&mut self, x: f32, y: f32, text: &Text) {
        if let Some((k, _)) = self.held {
            return self.slide_to(k, x);
        }
        let Some(mut d) = self.drag.take() else { return self.field_drag(x, y, text) };
        d.at = (x, y);
        d.going |= (x - d.from.0).abs() > SLACK || (y - d.from.1).abs() > SLACK;
        if d.going || matches!(d.what, Hold::Head) {
            // Past the end the timeline follows.
            let l = self.lay.lanes;
            if !matches!(d.what, Hold::Media(_)) || inside(l, x, y) {
                let over = if x > l.0 + l.2 - 16.0 { 24.0 } else if x < l.0 + 16.0 { -24.0 } else { 0.0 };
                let to = (self.sx + over).clamp(0.0, self.furthest().max(self.sx));
                d.from.0 -= to - self.sx;
                self.sx = to;
            }
            self.pull(&mut d);
            self.out.push(Out::Area(self.lay.tl));
        }
        self.drag = Some(d);
    }

    /// Works out where the held thing would go.
    fn pull(&mut self, d: &mut Drag) {
        let dt = (d.at.0 - d.from.0) as f64 / self.scale.pps as f64;
        match &mut d.what {
            Hold::Head => self.seek(self.time_at(d.at.0)),
            Hold::Move { id, group, track, delta } => {
                let Some(i) = self.items.iter().find(|i| i.id == *id) else { return };
                let mut moving = group.clone();
                moving.push(id.clone());
                let first = self.items.iter().filter(|x| moving.contains(&x.id)).map(|x| x.a).fold(i.a, f64::min);
                let a = i.a + dt;
                let (sa, sb) = (self.snapped(a, &moving) - a, self.snapped(a + i.b - i.a, &moving) - (a + i.b - i.a));
                // The end that has the shorter way to go.
                let s = if sa == 0.0 || (sb != 0.0 && sb.abs() < sa.abs()) { sb } else { sa };
                *delta = (dt + s).max(-first);
                *track = self.track_at(d.at.1).flatten().filter(|&n| self.takes(i, n)).unwrap_or(i.track);
            }
            Hold::Trim { id, edge, t } => {
                let Some(i) = self.items.iter().find(|i| i.id == *id) else { return };
                let (lo, hi) = match i.kind {
                    Kind::Clip(c) => reach(&self.p, &self.p.clips[c]),
                    _ => (0.0, f64::INFINITY),
                };
                let own = [i.id.clone()];
                *t = match edge {
                    Edge::Start => self.snapped(i.a + dt, &own).min(i.b - SHORTEST).max(lo),
                    Edge::End => self.snapped(i.b + dt, &own).max(i.a + SHORTEST).min(hi),
                };
            }
            Hold::Slip { delta, .. } | Hold::Slide { delta, .. } => *delta = dt,
            Hold::Media(_) => {}
        }
    }

    /// Whether item `i` may go to track `n`.
    fn takes(&self, i: &Item, n: usize) -> bool {
        let (from, to) = (&self.p.tracks[i.track], &self.p.tracks[n]);
        from.kind == to.kind && !to.locked
    }

    pub fn release(&mut self, x: f32, y: f32) {
        if let Some((k, v)) = self.held.take() {
            return self.set_num(k, v);
        }
        self.field_release();
        let Some(d) = self.drag.take() else { return };
        self.out.push(Out::Area(self.lay.tl));
        if !d.going {
            return;
        }
        let alone = self.mods.alt;
        match d.what {
            Hold::Head => {}
            Hold::Move { id, group, track, delta } => self.moved(&id, &group, track, delta),
            Hold::Trim { id, edge, t } => self.trimmed(&id, edge, t),
            Hold::Slip { id, delta } => {
                if let Some(c) = self.clip(&id).filter(|_| delta.abs() > 1e-3) {
                    let op = json!({"op": "slip", "clip": id, "delta": -delta * c.speed, "alone": alone});
                    self.op(op);
                }
            }
            Hold::Slide { id, delta } => {
                if delta.abs() > 1e-3 {
                    self.op(json!({"op": "slide", "clip": id, "delta": delta, "alone": alone}));
                }
            }
            Hold::Media(id) => {
                if let Some((track, at)) = self.drop_at(x, y) {
                    let push = self.mods.ctrl;
                    self.land(&id, track, at, push);
                }
            }
        }
    }

    /// The track (`None`: new ones) and the time a media let go here lands on.
    fn drop_at(&self, x: f32, y: f32) -> Option<(Option<u8>, f64)> {
        if x < self.lay.lanes.0 || !inside(self.lay.lanes, x, y) {
            return None;
        }
        Some((self.track_at(y)?.map(|n| n as u8), self.snapped(self.time_at(x), &[])))
    }

    /// Files over the editor, from another window. Whether it takes them there.
    pub fn files_over(&mut self, at: Option<(f32, f32)>) -> bool {
        let old = std::mem::take(&mut self.over);
        self.over = at.and_then(|(x, y)| self.drop_at(x, y));
        if old != self.over {
            self.out.push(Out::Area(self.lay.tl));
        }
        at.is_some()
    }

    /// Files let go: on the timeline they land there, elsewhere they join the
    /// media.
    pub fn files_dropped(&mut self, files: Vec<std::path::PathBuf>, x: f32, y: f32) {
        self.over = None;
        match self.drop_at(x, y) {
            Some((track, at)) if files.len() == 1 => {
                let push = self.mods.ctrl;
                self.bring(files, false, After::Land(track, at, push));
            }
            _ => self.import(files),
        }
    }

    fn moved(&mut self, id: &str, group: &[String], track: usize, delta: f64) {
        let Some(i) = self.items.iter().find(|i| i.id == id).cloned() else { return };
        if delta.abs() < 1e-4 && track == i.track {
            return;
        }
        let alone = self.mods.alt;
        let (mut list, mut links) = (Vec::new(), Vec::new());
        for x in std::iter::once(&i).chain(self.items.iter().filter(|x| group.contains(&x.id))) {
            let at = (x.a + delta).max(0.0);
            match x.kind {
                Kind::Clip(c) => {
                    // Linked clips move with the first of them.
                    let link = &self.p.clips[c].link;
                    if !link.is_empty() && !alone {
                        if links.contains(link) {
                            continue;
                        }
                        links.push(link.clone());
                    }
                    let mut op = json!({"op": "move_clip", "clip": x.id, "at": at, "alone": alone});
                    if x.id == i.id && track != i.track {
                        op["track"] = json!(self.p.tracks[track].id);
                    }
                    list.push(op);
                }
                Kind::Overlay(_) => list.push(json!({"op": "update_overlay", "id": x.id, "at": at})),
                Kind::Caption(_) => list.push(json!({"op": "update_caption", "id": x.id, "at": at})),
            }
        }
        self.ops(list);
    }

    fn trimmed(&mut self, id: &str, edge: Edge, to: f64) {
        let Some(i) = self.items.iter().find(|i| i.id == id).cloned() else { return };
        let was = if edge == Edge::Start { i.a } else { i.b };
        if (to - was).abs() < 1e-4 {
            return;
        }
        let alone = self.mods.alt;
        let op = match i.kind {
            Kind::Clip(n) => {
                let c = &self.p.clips[n];
                match (self.tool, edge) {
                    (Tool::Ripple, _) => json!({"op": "ripple_trim", "clip": id, "edge": if edge == Edge::Start { "in" } else { "out" }, "t": to, "alone": alone}),
                    (Tool::Roll, Edge::End) => json!({"op": "roll", "clip": id, "t": to, "alone": alone}),
                    (Tool::Roll, Edge::Start) => {
                        let Some(b) = self.p.clips.iter().find(|x| x.track == c.track && !x.ghost && (x.end() - c.at).abs() < 0.02) else { return };
                        json!({"op": "roll", "clip": b.id, "t": to, "alone": alone})
                    }
                    (_, Edge::Start) => json!({"op": "trim_clip", "clip": id, "at": to, "in": c.src_in + (to - c.at) * c.speed, "alone": alone}),
                    (_, Edge::End) => json!({"op": "trim_clip", "clip": id, "out": c.src_in + (to - c.at) * c.speed, "alone": alone}),
                }
            }
            Kind::Overlay(_) | Kind::Caption(_) => {
                let (a, b) = if edge == Edge::Start { (to, i.b) } else { (i.a, to) };
                let op = if matches!(i.kind, Kind::Overlay(_)) { "update_overlay" } else { "update_caption" };
                json!({"op": op, "id": id, "at": a, "dur": b - a})
            }
        };
        self.op(op);
    }

    // ---------- painting ----------

    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, fx: impl Fn(Ed) -> f32) {
        self.paint_grounds(cv);
        self.paint_stage(cv, text);
        self.paint_transport(cv, text, &fx);
        self.paint_tabs(cv, text, &fx);
        if self.lay.side.3 > 0.0 {
            self.paint_side(cv, text, &fx);
        }
        if self.lay.tl.3 > 0.0 {
            self.paint_timeline(cv, text, &fx);
        }
    }

    /// The panel and the names of the tracks stand on the side's ground, with no lines.
    fn paint_grounds(&self, cv: &mut Canvas) {
        let l = &self.lay;
        if !l.narrow {
            parts::side_ground(cv, (l.side.0, 0.0, l.side.2, l.side.1 + l.side.3));
        }
        if l.tl.3 > 0.0 {
            parts::side_ground(cv, (l.tl.0, l.tl.1, l.heads.2, l.tl.3));
        }
    }

    pub(crate) fn paint_stage(&self, cv: &mut Canvas, text: &mut Text) {
        let s = self.lay.stage;
        if s.2 < 1.0 || !cv.visible(s.0, s.1, s.2, s.3) {
            return;
        }
        match self.player.pic.as_ref().filter(|_| self.p.duration() > 0.0) {
            Some(p) => imageview::paint_scaled(cv, p.as_ref(), s, s, Quality::Fast),
            None if self.p.duration() > 0.0 => fill_rrect(cv, s.0, s.1, s.2, s.3, 10.0, rgba(0, 0, 0, 1.0)),
            None => {
                parts::tile(cv, s);
                icon::draw(cv, "ui/video", s.0 + s.2 / 2.0, s.1 + s.3 / 2.0, 44.0, theme::current().color("palette.faint"));
            }
        }
        if self.player.playing() && self.player.waiting() {
            let label = t("plugin.capture.preview.rendering");
            let w = text.width(label, 12.0, Weight::Regular) + 24.0;
            let r = (s.0 + (s.2 - w) / 2.0, s.1 + s.3 - 38.0, w, 26.0);
            fill_rrect(cv, r.0, r.1, r.2, r.3, 13.0, rgba(0, 0, 0, 0.65));
            text.draw(cv, label, r.0 + 12.0, r.1 + 17.0, 12.0, Weight::Regular, rgba(255, 255, 255, 0.92));
        }
    }

    fn paint_transport(&self, cv: &mut Canvas, text: &mut Text, fx: &impl Fn(Ed) -> f32) {
        let l = &self.lay;
        let r = l.transport;
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        let th = theme::current();
        let tools = self.tools();
        for (r, k) in &l.buttons {
            if let Some((_, name, _, on)) = tools.iter().find(|t| t.0 == *k) {
                IconButton::new(name).size(17.0).selected(*on).paint(cv, *r, fx(*k));
                continue;
            }
            let name = match k {
                Ed::Prev => "ui/skip-previous",
                Ed::Next => "ui/skip-next",
                Ed::Play if self.player.playing() => "ui/pause",
                Ed::Play => "ui/play",
                Ed::MarkIn => "ui/ramp-left",
                Ed::MarkOut => "ui/ramp-right",
                Ed::ClearRange => "ui/close",
                _ => "ui/expand",
            };
            IconButton::new(name).size(if *k == Ed::ClearRange { 13.0 } else { 17.0 }).paint(cv, *r, fx(*k));
        }
        let y = r.1 + r.3 / 2.0 + 5.0;
        text.draw_fit(cv, &timecode(self.player.time(), 1), l.time.0, y, 15.0, Weight::Bold, th.color("palette.text"), l.time.2);
        if let Some(label) = self.range_label() {
            text.draw_fit(cv, &label, l.range.0, y - 0.5, 12.0, Weight::Regular, th.color("palette.muted"), l.range.2 + 1.0);
        }
    }

    /// The tabs of the panel; in a narrow window the timeline is one of them.
    fn sides(&self) -> Vec<(Ed, Tab<'static>)> {
        use crate::icons as i;
        let tr = lite_ui::i18n::t;
        let mut v = vec![
            (Ed::Side(Side::Media), Tab { label: tr("plugin.capture.editor.media"), icon: i::library as lite_ui::icons::IconFn }),
            (Ed::Side(Side::Clip), Tab { label: tr("plugin.capture.editor.inspect"), icon: i::properties }),
            (Ed::Side(Side::Text), Tab { label: tr("plugin.capture.editor.text"), icon: i::text }),
            (Ed::Side(Side::Ai), Tab { label: tr("plugin.capture.editor.ai"), icon: i::wand }),
        ];
        if self.lay.narrow {
            v.insert(0, (Ed::Timeline, Tab { label: tr("lite.capture.timeline"), icon: i::scissors }));
        }
        v
    }

    fn paint_tabs(&self, cv: &mut Canvas, text: &mut Text, fx: &impl Fn(Ed) -> f32) {
        let r = self.lay.tabs;
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        let all = self.sides();
        let now = if all[0].0 == Ed::Timeline && !self.panel { Ed::Timeline } else { Ed::Side(self.side) };
        let at = all.iter().position(|(k, _)| *k == now).unwrap_or(0);
        let keys: Vec<Ed> = all.iter().map(|(k, _)| *k).collect();
        let list: Vec<Tab> = all.into_iter().map(|(_, t)| t).collect();
        let labels = tabs::labels_fit(text, r, &list);
        tabs::paint(cv, text, r, &list, at, labels, |i| fx(keys[i]));
        // Proposals wait on the last one.
        if !self.p.proposals.is_empty() {
            let c = tabs::rect(r, keys.len(), keys.len() - 1);
            lite_ui::canvas::fill_circle(cv, c.0 + c.2 - 9.0, c.1 + 8.0, 4.0, theme::current().color("palette.danger"));
        }
    }

    pub(crate) fn paint_timeline(&self, cv: &mut Canvas, text: &mut Text, fx: &impl Fn(Ed) -> f32) {
        let l = &self.lay;
        if !cv.visible(l.tl.0, l.tl.1, l.tl.2, l.tl.3) {
            return;
        }
        let th = theme::current();
        let (line, accent) = (th.color("control.separator"), th.color("palette.accent"));
        self.paint_heads(cv, text, fx);
        let on_board = self.board.is_some();
        let origin = (l.ruler.0 - self.sx, l.ruler.1, l.ruler.2 + self.sx, l.ruler.3);
        timeline::lanes(cv, l.ruler, |cv| {
            timeline::seconds_ruler(cv, text, origin, &self.scale);
            self.paint_band(cv);
        });
        timeline::lanes(cv, l.lanes, |cv| {
            if !on_board {
                timeline::seconds_grid(cv, (origin.0, l.lanes.1, origin.2, l.lanes.3), &self.scale);
            }
            for i in 0..self.p.tracks.len() {
                let r = self.head_row(i);
                if on_board {
                    fill_rrect(cv, l.lanes.0, r.1 + 2.0, l.lanes.2, r.3 - 4.0, 8.0, th.color("palette.soft"));
                    continue;
                }
                fill_rect(cv, l.lanes.0, r.1 + r.3 - 1.0, l.lanes.2, 1.0, line);
            }
            self.paint_items(cv, text, fx);
            self.paint_drop(cv, text);
        });
        // What spans every track.
        timeline::lanes(cv, (l.lanes.0, l.tl.1, l.lanes.2, l.tl.3), |cv| {
            self.paint_marks(cv);
            let x = self.x_of(self.player.time());
            timeline::playhead(cv, x, l.tl.1, l.tl.3);
            fill_rrect(cv, x.round() - 4.0, l.tl.1 + 1.0, 9.0, 9.0, 3.0, accent);
        });
    }

    /// What of the preview is rendered, along the ruler.
    fn paint_band(&self, cv: &mut Canvas) {
        let Some(plan) = &self.player.plan else { return };
        let th = theme::current();
        let (green, busy, failed, idle) = (rgba(0x3f, 0xb9, 0x50, 1.0), crate::warn(), th.color("palette.danger"), fade(th.color("palette.text"), 0.18));
        let y = self.lay.ruler.1 + self.lay.ruler.3 - 3.0;
        for v in &plan.video {
            let c = match v.state {
                Ready::Ready if v.partial => fade(green, 0.5),
                Ready::Ready => green,
                Ready::Busy | Ready::Queued => busy,
                Ready::Failed => failed,
                Ready::Idle => idle,
            };
            let (a, b) = (self.x_of(v.from), self.x_of(v.to));
            fill_rect(cv, a, y, b - a, 3.0, c);
        }
    }

    fn paint_heads(&self, cv: &mut Canvas, text: &mut Text, fx: &impl Fn(Ed) -> f32) {
        let l = &self.lay;
        if !cv.visible(l.heads.0, l.heads.1, l.heads.2, l.heads.3) {
            return;
        }
        let th = theme::current();
        let (fg, muted, line) = (th.color("palette.text"), th.color("palette.muted"), th.color("control.separator"));
        timeline::lanes(cv, l.heads, |cv| {
            for (i, tr) in self.p.tracks.iter().enumerate() {
                let r = self.head_row(i);
                let cy = r.1 + r.3 / 2.0;
                let tools = self.head_tools(i);
                let kind = match tr.kind.as_str() {
                    "audio" => "ui/volume",
                    "overlay" => "ui/magic-wand",
                    "captions" => "ui/type",
                    _ => "ui/video",
                };
                let s = if l.heads.2 < HEAD_W { 24.0 } else { TOOL };
                if !tools.iter().any(|(_, k)| matches!(k, Ed::Target(_))) {
                    icon::draw(cv, kind, r.0 + 4.0 + s / 2.0, cy, 15.0, muted);
                }
                let mut end = r.0 + r.2 - 6.0;
                for (b, k) in &tools {
                    let (name, on) = match k {
                        Ed::Target(_) => (kind, self.target_v.as_deref() == Some(&tr.id) || self.target_a.as_deref() == Some(&tr.id)),
                        Ed::Mute(_) => (if tr.muted { "hud/volume-muted" } else { "ui/volume" }, tr.muted),
                        Ed::Solo(_) => ("hud/headphones", tr.solo),
                        Ed::Hide(_) => (if tr.hidden { "ui/incognito" } else { "ui/eye" }, tr.hidden),
                        _ => (if tr.locked { "ui/lock" } else { "ui/unlock" }, tr.locked),
                    };
                    if !matches!(k, Ed::Target(_)) {
                        end = end.min(b.0);
                    }
                    IconButton::new(name).size(15.0).color(muted).corner(7.0).selected(on).paint(cv, *b, fx(*k));
                }
                let x = r.0 + 8.0 + s;
                text.draw_fit(cv, track_name(tr), x, cy + 4.0, 12.0, Weight::Medium, fg, end - x - 4.0);
                if self.board.is_none() {
                    fill_rect(cv, r.0, r.1 + r.3 - 1.0, r.2, 1.0, line);
                }
            }
        });
    }

    /// Where item `i` shows now: as the drag would leave it, and how much of
    /// its media slips.
    fn shown(&self, i: &Item) -> (usize, f64, f64, f64) {
        let still = (i.track, i.a, i.b, 0.0);
        let Some(d) = self.drag.as_ref().filter(|d| d.going) else { return still };
        match &d.what {
            Hold::Move { id, track, delta, .. } if *id == i.id => (*track, i.a + delta, i.b + delta, 0.0),
            Hold::Move { group, delta, .. } if group.contains(&i.id) => (i.track, i.a + delta, i.b + delta, 0.0),
            Hold::Trim { id, edge: Edge::Start, t } if *id == i.id => (i.track, *t, i.b, 0.0),
            Hold::Trim { id, edge: Edge::End, t } if *id == i.id => (i.track, i.a, *t, 0.0),
            Hold::Slip { id, delta } if *id == i.id => (i.track, i.a, i.b, -delta),
            Hold::Slide { id, delta } if *id == i.id => (i.track, i.a + delta, i.b + delta, 0.0),
            _ => still,
        }
    }

    fn paint_items(&self, cv: &mut Canvas, text: &mut Text, fx: &impl Fn(Ed) -> f32) {
        let th = theme::current();
        let (accent, fg) = (th.color("palette.accent"), th.color("palette.text"));
        let solo = self.p.tracks.iter().any(|t| t.solo);
        let first = |kind: &str| self.p.tracks.iter().position(|t| t.kind == kind);
        for (n, i) in self.items.iter().enumerate() {
            let (track, a, b, slip) = self.shown(i);
            let r = self.lane_rect(track, a, b);
            if !cv.visible(r.0 - 2.0, r.1 - 2.0, r.2 + 4.0, r.3 + 4.0) {
                continue;
            }
            let tr = &self.p.tracks[track];
            let color = match tr.kind.as_str() {
                kind if self.board.is_some() => lite_ui::loom::hex(super::board::hue(kind, track, first(kind) == Some(track))),
                "audio" => fade(accent, 0.55),
                "captions" => fade(fg, 0.5),
                _ => accent,
            };
            let look = ClipLook {
                label: &i.label,
                color,
                selected: self.sel.contains(&i.id),
                ghost: i.ghost,
                dim: tr.muted || tr.hidden || tr.locked || (solo && tr.kind == "audio" && !tr.solo),
                hover: fx(Ed::Clip(n as u16)),
                left: self.lay.lanes.0,
            };
            let media = |cv: &mut Canvas, inner| {
                if let Kind::Clip(c) = i.kind {
                    self.paint_media(cv, inner, &self.p.clips[c], (a - i.a, b - i.b, slip));
                }
            };
            if self.board.is_some() {
                timeline::solid_clip(cv, text, r, &look, media);
            } else {
                timeline::clip(cv, text, r, &look, media);
            }
            if let Kind::Clip(c) = i.kind {
                for k in &self.p.clips[c].keys {
                    let x = self.x_of(a + k.t);
                    if x <= r.0 + r.2 {
                        timeline::key_mark(cv, x, r.1 + r.3 - 7.0, fg);
                    }
                }
            }
            if i.linked && r.2 > 30.0 && r.3 >= 36.0 {
                icon::draw(cv, "ui/link", r.0 + r.2 - 10.0, r.1 + 8.0, 9.0, fade(fg, 0.7));
            }
        }
    }

    /// How loud the timeline is at the playhead, 0 to 1.
    pub fn loud_now(&self) -> f32 {
        let now = self.player.time();
        let on = self.p.clips.iter().filter(|c| !c.ghost && now >= c.at && now < c.end());
        on.filter(|c| self.p.track(&c.track).is_some_and(|t| t.kind == "audio" && !t.muted))
            .filter_map(|c| {
                let Some(Made::Peaks(p)) = self.loader.get(&Want::Peaks(self.p.media(&c.media)?.path.clone(), c.audio_track)) else { return None };
                let i = (c.src_at(now - c.at) * p.rate as f64) as usize;
                Some((*p.max.get(i)? as f32 / 127.0) * c.volume as f32)
            })
            .fold(0.0, f32::max)
    }

    /// The film or the sound of a clip. `moved`: how far a drag took its ends,
    /// and slipped what it shows, in seconds of the timeline.
    fn paint_media(&self, cv: &mut Canvas, r: R, c: &Clip, moved: (f64, f64, f64)) {
        let Some(m) = self.p.media(&c.media) else { return };
        // A move takes both ends the same way: it shows the same part.
        let (da, db) = if (moved.0 - moved.1).abs() < 1e-9 { (0.0, 0.0) } else { (moved.0, moved.1) };
        let u = (da + moved.2, c.len() + db + moved.2);
        let (from, to) = if c.hold > 0.0 { (c.src_in, c.src_in) } else { (c.src_at(u.0), c.src_at(u.1)) };
        if self.p.track(&c.track).is_some_and(|t| t.kind == "audio") {
            if let Some(Made::Peaks(p)) = self.loader.get(&Want::Peaks(m.path.clone(), c.audio_track)) {
                let k = p.rate as f64;
                let gain = c.volume as f32 * 10f32.powf(c.fx.gain_db as f32 / 20.0);
                timeline::sound(cv, r, &p.min, &p.max, from.min(to) * k, from.max(to) * k, gain, if self.board.is_some() { fade(lite_ui::loom::hex(0x15161a), if r.3 < 20.0 { 0.3 } else { 0.6 }) } else { fade(theme::current().color("palette.text"), 0.6) });
            }
        } else if visual(m) && r.3 >= 20.0 {
            if let Some(Made::Strip(s)) = self.loader.get(&Want::Strip(m.path.clone())) {
                let d = if m.info.duration > 0.0 { m.info.duration } else { c.len().max(0.1) };
                timeline::film(cv, r, s.as_ref(), STRIP, from / d, to / d);
            }
        }
    }

    /// Where a media held over the timeline would land.
    fn paint_drop(&self, cv: &mut Canvas, text: &mut Text) {
        let th = theme::current();
        let accent = th.color("palette.accent");
        let l = &self.lay;
        let (over, media) = match &self.drag {
            Some(Drag { what: Hold::Media(id), going: true, at, .. }) => (self.drop_at(at.0, at.1), self.p.media(id)),
            _ => (self.over, None),
        };
        let holding = media.is_some() || self.over.is_some();
        let end = l.lanes.1 + l.tops[l.tops.len() - 1] - self.sy.offset();
        if holding {
            let on = matches!(over, Some((None, _)));
            fill_rrect(cv, l.lanes.0 + 4.0, end + 3.0, l.lanes.2 - 8.0, NEW_H - 6.0, 6.0, fade(accent, if on { 0.32 } else { 0.12 }));
            text.draw_fit(cv, t("plugin.capture.media.newTrack"), l.lanes.0 + 14.0, end + NEW_H / 2.0 + 4.0, 12.0, Weight::Regular, th.color("palette.muted"), l.lanes.2 - 28.0);
        }
        let Some((track, at)) = over else { return };
        let len = media.map_or(3.0, |m| if m.info.kind == "image" { 5.0 } else { m.info.duration });
        if let Some(n) = track {
            let n = n as usize;
            let ok = media.is_none_or(|m| fits(m, &self.p.tracks[n])) && !self.p.tracks[n].locked;
            let r = self.lane_rect(n, at, at + len);
            fill_rrect(cv, r.0, r.1, r.2, r.3, 5.0, fade(if ok { accent } else { th.color("palette.danger") }, 0.4));
        }
    }

    /// Markers, transitions, proposed cuts and the In and Out points.
    fn paint_marks(&self, cv: &mut Canvas) {
        let th = theme::current();
        let l = &self.lay;
        let (accent, danger) = (th.color("palette.accent"), th.color("palette.danger"));
        let mut band = |a: f64, b: f64, top: f32, h: f32, c| {
            let (x0, x1) = (self.x_of(a), self.x_of(b));
            fill_rect(cv, x0, top, x1 - x0, h, c);
        };
        for op in self.p.proposals.iter().flat_map(|p| &p.ops).filter(|o| o["op"] == "cut_ranges") {
            for r in op["ranges"].as_array().into_iter().flatten() {
                if let (Some(a), Some(b)) = (r[0].as_f64(), r[1].as_f64()) {
                    band(a, b, l.lanes.1, l.lanes.3, fade(danger, 0.25));
                }
            }
        }
        for x in self.p.transitions.iter().filter(|x| x.kind != "crossfade") {
            let Some(i) = self.items.iter().find(|i| i.id == x.a) else { continue };
            let r = self.lane_rect(i.track, i.a, i.b);
            let top = r.1.max(l.lanes.1);
            band(i.b - x.dur / 2.0, i.b + x.dur / 2.0, top, r.1 + r.3 - top, fade(accent, 0.45));
        }
        if self.range.0.is_some() || self.range.1.is_some() {
            let (a, b) = (self.range.0.unwrap_or(0.0), self.range.1.unwrap_or(self.p.duration()));
            if b > a {
                band(a, b, l.tl.1, l.tl.3, fade(accent, 0.10));
                for x in [self.x_of(a), self.x_of(b) - 2.0] {
                    fill_rect(cv, x, l.tl.1, 2.0, l.tl.3, accent);
                }
            }
        }
        for m in &self.p.markers {
            let x = self.x_of(m.t).round();
            fill_rect(cv, x, l.tl.1, 1.0, l.tl.3, fade(danger, 0.7));
            icon::draw(cv, "ui/pin", x, l.tl.1 + 8.0, 10.0, danger);
        }
    }

    /// The export's progress, a thin line under the bar.
    pub fn paint_progress(&self, cv: &mut Canvas, r: R) {
        if let Some(e) = self.export.as_ref().filter(|_| self.exporting()) {
            feedback::progress(cv, r, e.job().progress, false);
        }
    }

    pub(super) fn stop_back(&mut self) {
        self.back = None;
    }

    /// Backwards at real speed from here.
    pub(super) fn go_back(&mut self) {
        self.player.pause();
        self.back = Some((Instant::now(), self.player.time()));
        self.out.push(Out::Area(self.lay.transport));
    }
}

#[cfg(test)]
mod tests {
    use lite_capture_core::editor::project::apply_all;

    use super::*;

    fn project() -> Project {
        let mut p = Project::default();
        let info = |kind: &str, secs| lite_capture_core::editor::media::Info { kind: kind.into(), duration: secs, width: 640, height: 360, fps: 30.0, audio_tracks: 1, has_video: kind == "video" };
        let id = p.add_media(std::path::Path::new("/x/film.mp4"), info("video", 10.0), Vec::new());
        p.place_media(&id, 0.0);
        p
    }

    #[test]
    fn a_film_and_its_sound_are_two_linked_items() {
        let p = project();
        let v = items(&p);
        assert_eq!(v.len(), 2);
        assert!(v.iter().all(|i| i.linked && i.b == 10.0));
        assert_ne!(v[0].track, v[1].track);
    }

    #[test]
    fn a_trim_ends_where_the_media_does() {
        let mut p = project();
        let id = p.clips[0].id.clone();
        apply_all(&mut p, &[json!({"op": "trim_clip", "clip": id, "at": 2.0, "in": 2.0}), json!({"op": "trim_clip", "clip": id, "out": 8.0})]).unwrap();
        let c = p.clips[0].clone();
        assert_eq!(reach(&p, &c), (0.0, 10.0));
        // At double speed half as much is left at both ends.
        let fast = Clip { speed: 2.0, at: 5.0, ..c.clone() };
        assert_eq!(reach(&p, &fast), (4.0, 9.0));
        let back = Clip { reverse: true, ..fast };
        assert_eq!(reach(&p, &back), (4.0, 9.0));
        let held = Clip { hold: 2.0, ..c };
        assert_eq!(reach(&p, &held), (0.0, f64::INFINITY));
    }
}
