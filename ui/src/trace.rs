//! What happens in a window, written as JSON lines to the file named by `LITE_UI_TRACE`,
//! for the interaction tests: the input, what was repainted because of it, and on request
//! (the message `trace tree`) the controls on screen ([`crate::access`]), and every text and
//! icon with its place, size and color: enough to tell how a window is laid out without
//! looking at a picture of it.
//!
//! Without the variable nothing is kept or written: each place that could costs one test.

use crate::access::Tree;
use crate::geom::R;
use crate::{tiny_skia, Canvas};
use serde_json::{json, Value};
use std::fs::File;
use std::io::Write;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;

/// The message that asks for the controls of every surface.
pub(crate) const ASK: &str = "trace tree";

fn file() -> Option<&'static File> {
    static FILE: OnceLock<Option<File>> = OnceLock::new();
    FILE.get_or_init(|| std::env::var_os("LITE_UI_TRACE").and_then(|p| File::options().create(true).append(true).open(p).ok())).as_ref()
}

#[inline]
pub(crate) fn on() -> bool {
    file().is_some()
}

/// One line; `what` is not made when nothing is traced.
pub(crate) fn line(what: impl FnOnce() -> Value) {
    if let Some(mut f) = file() {
        let mut s = what().to_string();
        s.push('\n');
        // One write per line: two programs tracing into one file do not mix.
        let _ = f.write_all(s.as_bytes());
    }
}

/// Counts the `trace tree` requests: a layer the app paints by itself compares it with the
/// last it answered.
static ASKED: AtomicU32 = AtomicU32::new(0);

pub(crate) fn ask() {
    ASKED.fetch_add(1, Ordering::Relaxed);
}

#[inline]
pub(crate) fn asked() -> u32 {
    ASKED.load(Ordering::Relaxed)
}

/// Whole pixels are enough to tell where something is, and keep the lines short.
fn rect(r: R) -> Value {
    json!([r.0.round(), r.1.round(), r.2.round(), r.3.round()])
}

/// Half pixels: a text is measured, a tenth of a pixel tells nothing.
fn half(v: f32) -> f32 {
    (v * 2.0).round() / 2.0
}

thread_local! {
    /// The texts and icons painted since the last tree.
    static INK: std::cell::RefCell<[Vec<Value>; 2]> = const { std::cell::RefCell::new([Vec::new(), Vec::new()]) };
}

/// Something painted in `r`, kept for the next tree with what `more` says of it.
#[cold]
fn ink(cv: &Canvas, list: usize, r: R, mut what: Value) {
    let (at, clip) = cv.on_surface(r);
    let (right, bottom) = ((at.0 + at.2).min(clip.0 + clip.2), (at.1 + at.3).min(clip.1 + clip.3));
    let (left, top) = (at.0.max(clip.0), at.1.max(clip.1));
    if right <= left || bottom <= top {
        return;
    }
    what["rect"] = json!([half(at.0), half(at.1), half(at.2), half(at.3)]);
    what["seen"] = json!([half(left), half(top), half(right - left), half(bottom - top)]);
    INK.with(|i| i.borrow_mut()[list].push(what));
}

/// How tall a capital letter is, of the text's size.
const CAPITAL: f32 = 0.711;

/// The text `s`, from `x`, its baseline at `y`, `size` as painted. Its rectangle goes from the
/// top of the capitals to the baseline: what the eye lines up.
#[inline]
pub(crate) fn text(cv: &Canvas, s: &str, (x, y, width): (f32, f32, impl FnOnce() -> f32), size: f32, weight: crate::Weight, color: tiny_skia::Color) {
    if cv.asks() && on() && !s.trim().is_empty() {
        let cap = size * CAPITAL;
        ink(cv, 0, (x, y - cap, width(), cap), json!({ "s": s, "size": half(size), "weight": format!("{weight:?}"), "color": hex(color) }));
    }
}

/// Icon `name`, `s` wide, around (`cx`, `cy`).
#[inline]
pub(crate) fn icon(cv: &Canvas, name: &str, cx: f32, cy: f32, s: f32, color: tiny_skia::Color) {
    if cv.asks() && on() {
        ink(cv, 1, (cx - s / 2.0, cy - s / 2.0, s, s), json!({ "name": name, "color": hex(color) }));
    }
}

/// A dialog was painted over `r`: what is under it is not seen any more.
pub(crate) fn bury(r: R) {
    INK.with(|i| {
        for list in i.borrow_mut().iter_mut() {
            list.retain(|v| {
                let at = |k: usize| v["rect"][k].as_f64().unwrap_or(0.0) as f32;
                !crate::geom::inside(r, at(0) + at(2) / 2.0, at(1) + at(3) / 2.0)
            });
        }
    });
}

fn hex(c: tiny_skia::Color) -> String {
    let c = c.to_color_u8();
    format!("#{:02x}{:02x}{:02x}{:02x}", c.red(), c.green(), c.blue(), c.alpha())
}

/// Surface `id` was painted over `damage`.
pub(crate) fn painted(id: usize, damage: R) {
    line(|| json!({ "t": "paint", "id": id, "rect": rect(damage) }));
}

/// `at`: where the surface is in the window the input goes to.
pub(crate) fn tree(id: usize, at: (f32, f32), size: (f32, f32), tree: &Tree) {
    let [texts, icons] = INK.with(|i| std::mem::take(&mut *i.borrow_mut()));
    let moved = |r: R| rect((r.0 + at.0, r.1 + at.1, r.2, r.3));
    let place = |mut all: Vec<Value>| {
        for v in &mut all {
            for key in ["rect", "seen"] {
                for (i, by) in [at.0, at.1].into_iter().enumerate() {
                    v[key][i] = json!(v[key][i].as_f64().unwrap_or(0.0) + by as f64);
                }
            }
        }
        all
    };
    let (texts, icons) = (place(texts), place(icons));
    line(|| {
        let nodes: Vec<Value> = tree
            .nodes
            .iter()
            .map(|n| {
                json!({
                    "role": format!("{:?}", n.role), "name": n.info.name, "rect": moved(n.rect), "seen": moved(n.seen),
                    "parent": n.parent, "on": n.info.on, "value": n.info.value, "max": n.info.max, "disabled": n.info.disabled,
                })
            })
            .collect();
        json!({ "t": "tree", "id": id, "size": [size.0, size.1], "nodes": nodes, "texts": texts, "icons": icons })
    });
}
