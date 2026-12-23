//! The seams between tiles: dragging the gap between two tiles moves it, as
//! LiteAura's splitters do.
//!
//! Each gap of the workspace on screen has a see-through strip of its own under the
//! windows (layer `bottom`), so nothing that floats is ever covered. The strip is as
//! wide as the gap and [`PASS`] pixels more on each side, where Lite's tiles let the
//! pointer through. A strip that is pressed keeps the pointer until the button goes
//! up and stays where it is meanwhile, so the numbers it reports do not move with
//! the tiles.

use lite_ui::app::{Anchor, App, Cx, Id, KeyboardInteractivity, Layer, LayerSpec, Pointer, BTN_LEFT};
use lite_ui::edges::PASS;
use serde_json::Value;

type Rect = (i32, i32, i32, i32);

/// No tile gets smaller than this (sway refuses less).
const MIN: (i32, i32) = (100, 60);

/// The line between a tile (or a group of them) and the next.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seam {
    /// What ends at it, by container.
    pub con: i64,
    /// Between side by side tiles: it moves across. Else up and down.
    pub across: bool,
    /// The strip, from the output's corner.
    pub strip: Rect,
}

impl Seam {
    pub fn spec(&self) -> LayerSpec {
        let (x, y, w, h) = self.strip;
        LayerSpec {
            layer: Layer::Bottom,
            namespace: "lite-bar-seam",
            anchor: Anchor::Top | Anchor::Left,
            size: (w as u32, h as u32),
            exclusive: -1,
            margin: (y, 0, 0, x),
            keyboard: KeyboardInteractivity::None,
        }
    }
}

/// A seam being dragged.
struct Drag {
    seam: Seam,
    /// Where the pointer and the seam were at the press.
    from: f32,
    edge: i32,
    /// Where the seam is wanted, when that is not done yet.
    to: Option<i32>,
}

/// The strips on screen.
#[derive(Default)]
pub struct Strips {
    all: Vec<(Id, Seam)>,
    drag: Option<Drag>,
}

impl Strips {
    pub fn has(&self, id: Id) -> bool {
        self.all.iter().any(|(i, _)| *i == id)
    }

    /// Puts a strip on every seam; the ones that are there already stay.
    pub fn show<A: App>(&mut self, cx: &mut Cx<A>, seams: Vec<Seam>) {
        if self.drag.is_some() {
            return; // Again once it is let go.
        }
        let mut old = std::mem::take(&mut self.all);
        for s in seams {
            let kept = old.iter().position(|(_, o)| (o.strip, o.across) == (s.strip, s.across));
            let id = match kept {
                Some(i) => old.swap_remove(i).0,
                None => cx.create(s.spec()),
            };
            self.all.push((id, s));
        }
        for (id, _) in old {
            cx.destroy(id);
        }
    }

    /// The compositor took a strip away (its screen is gone).
    pub fn closed(&mut self, id: Id) {
        if self.has(id) {
            self.all.retain(|(i, _)| *i != id);
            self.drag = None;
        }
    }

    /// True when a drag ended. `edge` reads where a seam is.
    pub fn pointer<A: App>(&mut self, cx: &mut Cx<A>, id: Id, ev: Pointer, edge: impl FnOnce(&Seam) -> Option<i32>) -> bool {
        let Some(seam) = self.all.iter().find(|(i, _)| *i == id).map(|(_, s)| *s) else { return false };
        let along = |x: f32, y: f32| if seam.across { x } else { y };
        match ev {
            Pointer::Enter { .. } => cx.resize_cursor(seam.across),
            Pointer::Press { button: BTN_LEFT, x, y } => {
                self.drag = edge(&seam).map(|edge| Drag { seam, from: along(x, y), edge, to: None });
            }
            Pointer::Motion { x, y } => {
                if let Some(d) = &mut self.drag {
                    d.to = Some(d.edge + (along(x, y) - d.from).round() as i32);
                }
            }
            Pointer::Release { button: BTN_LEFT, .. } => return self.drag.is_some(),
            _ => {}
        }
        false
    }

    /// Where the dragged seam is wanted, once: many motions make one step.
    pub fn step(&mut self) -> Option<(Seam, i32)> {
        let d = self.drag.as_mut()?;
        Some((d.seam, d.to.take()?))
    }

    pub fn drop_it(&mut self) {
        self.drag = None;
    }
}

fn rect(v: &Value) -> Rect {
    let g = |k: &str| v["rect"][k].as_i64().unwrap_or(0) as i32;
    (g("x"), g("y"), g("width"), g("height"))
}

fn kids(v: &Value) -> impl Iterator<Item = &Value> {
    v["nodes"].as_array().into_iter().flatten()
}

/// Whether the children of `v` stand side by side; `None` when only one shows.
fn across(v: &Value) -> Option<bool> {
    match v["layout"].as_str()? {
        "splith" => Some(true),
        "splitv" => Some(false),
        _ => None,
    }
}

fn any(v: &Value, is: &impl Fn(&Value) -> bool) -> bool {
    is(v) || kids(v).chain(v["floating_nodes"].as_array().into_iter().flatten()).any(|c| any(c, is))
}

/// The seams of the workspace shown on the output that has the focus.
pub fn seams(tree: &Value) -> Vec<Seam> {
    let outputs = || kids(tree).filter(|o| o["name"] != "__i3");
    let focus = |v: &Value| v["focused"] == true;
    let mut out = Vec::new();
    let Some(o) = outputs().find(|o| any(o, &focus)).or_else(|| outputs().next()) else { return out };
    let Some(w) = kids(o).find(|w| w["type"] == "workspace" && w["name"] == o["current_workspace"]) else { return out };
    if any(w, &|c| c["type"] != "workspace" && c["fullscreen_mode"].as_i64().unwrap_or(0) != 0) {
        return out;
    }
    let at = rect(o);
    collect(w, (at.0, at.1), &mut out);
    out
}

/// The inner ones first: where two strips meet the outer one, made later, is on top.
fn collect(v: &Value, at: (i32, i32), out: &mut Vec<Seam>) {
    for c in kids(v) {
        collect(c, at, out);
    }
    let Some(across) = across(v) else { return };
    let all: Vec<&Value> = kids(v).collect();
    for p in all.windows(2) {
        let (a, b) = (rect(p[0]), rect(p[1]));
        let pass = PASS as i32;
        let strip = if across {
            let from = a.0 + a.2 - pass;
            (from - at.0, a.1 - at.1, b.0 + pass - from, a.3)
        } else {
            let from = a.1 + a.3 - pass;
            (a.0 - at.0, from - at.1, a.2, b.1 + pass - from)
        };
        if strip.2 > 0 && strip.3 > 0 {
            out.push(Seam { con: p[0]["id"].as_i64().unwrap_or(0), across, strip });
        }
    }
}

/// The container `con` and what follows it.
fn pair(v: &Value, con: i64) -> Option<(Rect, Rect)> {
    let all: Vec<&Value> = kids(v).collect();
    if let Some(p) = all.windows(2).find(|p| p[0]["id"].as_i64() == Some(con)) {
        return Some((rect(p[0]), rect(p[1])));
    }
    all.into_iter().find_map(|c| pair(c, con))
}

/// Where the seam after `con` is now.
pub fn edge(tree: &Value, con: i64, across: bool) -> Option<i32> {
    pair(tree, con).map(|(a, _)| if across { a.0 + a.2 } else { a.1 + a.3 })
}

/// The command that brings the seam after `con` to `to`, as far as both sides allow.
pub fn pull(tree: &Value, con: i64, across: bool, to: i32) -> Option<String> {
    let (a, b) = pair(tree, con)?;
    let (from, now, end, min, way) = if across { (a.0, a.0 + a.2, b.0 + b.2, MIN.0, "right") } else { (a.1, a.1 + a.3, b.1 + b.3, MIN.1, "down") };
    let by = to.min(end - min).max(from + min) - now;
    let how = if by > 0 { "grow" } else { "shrink" };
    (by != 0).then(|| format!("[con_id={con}] resize {how} {way} {} px", by.abs()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1000 x 600 under a 30 px bar on a second output: one tile, and two in a column.
    fn tree(full: i64) -> Value {
        serde_json::from_str(&format!(
            r#"{{"nodes":[{{"name":"__i3","nodes":[]}},{{"name":"A","rect":{{"x":2000,"y":0,"width":1000,"height":630}},"current_workspace":"1","nodes":[
              {{"type":"workspace","name":"2","layout":"splith","nodes":[{{"id":8,"nodes":[]}},{{"id":9,"nodes":[]}}]}},
              {{"type":"workspace","name":"1","layout":"splith","fullscreen_mode":1,"nodes":[
                {{"id":3,"focused":true,"fullscreen_mode":{full},"nodes":[],"rect":{{"x":2004,"y":34,"width":494,"height":592}}}},
                {{"id":4,"layout":"splitv","rect":{{"x":2502,"y":34,"width":494,"height":592}},"nodes":[
                  {{"id":5,"nodes":[],"rect":{{"x":2502,"y":34,"width":494,"height":294}}}},
                  {{"id":6,"nodes":[],"rect":{{"x":2502,"y":332,"width":494,"height":294}}}}]}}]}}]}}]}}"#
        ))
        .unwrap()
    }

    #[test]
    fn a_strip_in_every_gap() {
        let p = PASS as i32;
        let s = seams(&tree(0));
        assert_eq!(s, [Seam { con: 5, across: false, strip: (502, 328 - p, 494, 4 + 2 * p) }, Seam { con: 3, across: true, strip: (498 - p, 34, 4 + 2 * p, 592) }]);
        // A full screen window has none.
        assert_eq!(seams(&tree(1)), []);
    }

    #[test]
    fn a_seam_goes_where_it_is_pulled_as_far_as_the_tiles_allow() {
        let t = tree(0);
        assert_eq!(edge(&t, 3, true), Some(2498));
        assert_eq!(pull(&t, 3, true, 2550).as_deref(), Some("[con_id=3] resize grow right 52 px"));
        assert_eq!(pull(&t, 5, false, 300).as_deref(), Some("[con_id=5] resize shrink down 28 px"));
        assert_eq!(pull(&t, 3, true, 2498), None);
        assert_eq!(pull(&t, 3, true, 0).as_deref(), Some("[con_id=3] resize shrink right 394 px"));
        // The last tile has no seam after it.
        assert_eq!(pull(&t, 6, false, 300), None);
    }
}
