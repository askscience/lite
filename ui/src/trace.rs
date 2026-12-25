//! What happens in a window, written as JSON lines to the file named by `LITE_UI_TRACE`,
//! for the interaction tests: the input, what was repainted because of it, and on request
//! (the message `trace tree`) the controls on screen ([`crate::access`]).
//!
//! Without the variable nothing is kept or written: each place that could costs one test.

use crate::access::Tree;
use crate::geom::R;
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

/// Surface `id` was painted over `damage`.
pub(crate) fn painted(id: usize, damage: R) {
    line(|| json!({ "t": "paint", "id": id, "rect": rect(damage) }));
}

/// `at`: where the surface is in the window the input goes to.
pub(crate) fn tree(id: usize, at: (f32, f32), size: (f32, f32), tree: &Tree) {
    let moved = |r: R| rect((r.0 + at.0, r.1 + at.1, r.2, r.3));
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
        json!({ "t": "tree", "id": id, "size": [size.0, size.1], "nodes": nodes })
    });
}
