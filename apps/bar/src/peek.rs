//! The bar over a full screen window. sway draws such a window above the bar's
//! layer, so a thin strip of the top edge, above everything, waits for the pointer:
//! the window then leaves full screen and sits below the bar, without being covered,
//! and takes the screen again when the pointer is gone.

use std::time::{Duration, Instant};

use lite_core::sway::Ipc;
use lite_ui::app::{Anchor, App, Cx, Id, KeyboardInteractivity, Layer, LayerSpec, Pointer};
use serde_json::Value;

type Rect = (i64, i64, i64, i64);

/// The strip's height.
const EDGE: u32 = 2;
/// How long the pointer stays on the edge before the bar comes, so that passing by does nothing.
const DWELL: Duration = Duration::from_millis(200);
/// How long after the pointer left the bar the window takes the screen again.
const LINGER: Duration = Duration::from_millis(500);
/// The pointer never reached the bar.
const LOST: Duration = Duration::from_secs(3);

/// The window that made room for the bar.
struct Shown {
    con: i64,
    /// Where a floating window was, before it was fitted below the bar.
    was: Option<Rect>,
}

#[derive(Default)]
pub struct Peek {
    strip: Option<Id>,
    shown: Option<Shown>,
    /// When to bring the bar, or to give the screen back.
    at: Option<Instant>,
}

/// The node `con` of the tree, with whether it floats and its workspace's area.
fn find(n: &Value, con: i64, floating: bool, area: Rect) -> Option<(&Value, bool, Rect)> {
    let area = if n["type"] == "workspace" { rect(n) } else { area };
    if n["id"].as_i64() == Some(con) {
        return Some((n, floating, area));
    }
    [("nodes", floating), ("floating_nodes", true)].into_iter().find_map(|(key, f)| n[key].as_array().into_iter().flatten().find_map(|c| find(c, con, f, area)))
}

fn rect(n: &Value) -> Rect {
    let v = |k: &str| n["rect"][k].as_i64().unwrap_or(0);
    (v("x"), v("y"), v("width"), v("height"))
}

fn place(con: i64, r: Rect) -> String {
    format!("[con_id={con}] resize set width {} px height {} px, move absolute position {} {}", r.2, r.3, r.0, r.1)
}

impl Peek {
    pub fn is_strip(&self, id: Id) -> bool {
        self.strip == Some(id)
    }

    /// The window now out of full screen for the bar.
    pub fn window(&self) -> Option<i64> {
        self.shown.as_ref().map(|s| s.con)
    }

    /// Keeps the strip only while there is a full screen window to come back over.
    pub fn watch<A: App>(&mut self, cx: &mut Cx<A>, fullscreen: bool) {
        let wanted = fullscreen && self.shown.is_none();
        if wanted && self.strip.is_none() {
            self.strip = Some(cx.create(LayerSpec {
                layer: Layer::Overlay,
                namespace: "lite-bar-edge",
                anchor: Anchor::Top | Anchor::Left | Anchor::Right,
                size: (0, EDGE),
                exclusive: -1,
                margin: (0, 0, 0, 0),
                keyboard: KeyboardInteractivity::None,
            }));
        } else if !wanted {
            if let Some(id) = self.strip.take() {
                cx.destroy(id);
                self.at = self.at.filter(|_| self.shown.is_some());
            }
        }
    }

    pub fn closed(&mut self, id: Id) {
        if self.is_strip(id) {
            self.strip = None;
        }
    }

    pub fn strip_pointer(&mut self, ev: &Pointer) {
        match ev {
            Pointer::Enter { .. } => self.at = Some(Instant::now() + DWELL),
            Pointer::Leave => self.at = None,
            _ => {}
        }
    }

    /// The pointer came on the bar (`true`) or left it.
    pub fn bar_pointer(&mut self, on: bool) {
        if self.shown.is_some() {
            self.at = (!on).then(|| Instant::now() + LINGER);
        }
    }

    pub fn wake_in(&self) -> Option<Duration> {
        self.at.map(|t| t.saturating_duration_since(Instant::now()))
    }

    /// Does what is due. `full` is the focused window when it is full screen,
    /// `focused` the focused window, `held` whether a menu or a panel of the bar is open.
    pub fn tick(&mut self, ipc: &mut Ipc, full: Option<i64>, focused: Option<i64>, held: bool) {
        if self.at.is_none_or(|t| Instant::now() < t) {
            return;
        }
        self.at = None;
        if self.shown.is_none() {
            if let Some(con) = full {
                self.show(ipc, con);
            }
        } else if held {
            self.at = Some(Instant::now() + LINGER);
        } else {
            let same = self.window() == focused;
            self.give_back(ipc, same);
        }
    }

    fn show(&mut self, ipc: &mut Ipc, con: i64) {
        ipc.command(&format!("[con_id={con}] fullscreen disable"));
        let mut was = None;
        if let Some(tree) = ipc.tree() {
            // A tile is below the bar by itself; a floating window is fitted there.
            if let Some((node, true, area)) = find(&tree, con, false, (0, 0, 0, 0)) {
                was = Some(rect(node));
                ipc.command(&place(con, area));
            }
        }
        self.shown = Some(Shown { con, was });
        self.at = Some(Instant::now() + LOST);
    }

    /// Puts the window back as it was; `full` takes the screen again (not when the
    /// person went on to another window, or asked to leave full screen).
    pub fn give_back(&mut self, ipc: &mut Ipc, full: bool) {
        let Some(s) = self.shown.take() else { return };
        self.at = None;
        if let Some(r) = s.was {
            ipc.command(&place(s.con, r));
        }
        if full {
            ipc.command(&format!("[con_id={}] fullscreen enable", s.con));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_floating_window_and_its_area_are_found() {
        let tree: Value = serde_json::from_str(
            r#"{"nodes":[{"nodes":[{"type":"workspace","rect":{"x":0,"y":30,"width":1280,"height":770},
            "nodes":[{"id":3,"nodes":[]}],"floating_nodes":[{"id":4,"rect":{"x":10,"y":50,"width":400,"height":300}}]}]}]}"#,
        )
        .unwrap();
        let (n, floating, area) = find(&tree, 4, false, (0, 0, 0, 0)).unwrap();
        assert_eq!((rect(n), floating, area), ((10, 50, 400, 300), true, (0, 30, 1280, 770)));
        assert!(!find(&tree, 3, false, (0, 0, 0, 0)).unwrap().1);
        assert!(find(&tree, 9, false, (0, 0, 0, 0)).is_none());
    }
}
