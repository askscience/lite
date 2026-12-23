//! Tiling (Settings › Desktop › Layout): Lite's windows share the screen instead
//! of floating.
//!
//! sway does the tiling; the config floats every Lite window
//! (`for_window [app_id="^lite-"] floating enable`). While Tiling is on, the bar
//! adds a later rule that tiles new ones before they are first shown, and keeps
//! the focused tile split along its longer side, so the next window takes half of
//! it. Switching moves the open windows over: into tiles in the order they stand
//! on the screen, and back to the places they had. A window floated on its own
//! ($mod+Shift+space) stays so until the next switch.
//!
//! It works on the sway events the bar already gets for the window menu: nothing
//! polls, and in Windows mode an event costs nothing here.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use lite_core::sway::Ipc;
use lite_core::{bus, sway, Settings};
use serde_json::Value;

use crate::seams::{self, Seam};

type Rect = (i32, i32, i32, i32);

/// The rule's windows: every Lite app but the password dialog.
const APPS: &str = "^lite-(?!polkit-agent)";
const BROWSER: &str = "lite-browser";
/// How far apart windows with no place of their own stand.
const CASCADE: i32 = 28;
/// How long after a change the seams are looked at: once for a burst of events.
const SETTLE: Duration = Duration::from_millis(60);
/// Super held longer than this over tiles is no tap: a tile that is being moved with
/// the mouse stays in its place until it is dropped.
const TAP: Duration = Duration::from_millis(600);

#[derive(Default)]
pub struct Tiler {
    on: bool,
    gap: Option<u32>,
    /// Where the windows were before they were tiled, by container.
    places: HashMap<i64, Rect>,
    /// Rules added so far (sway keeps one of two equal ones).
    rules: u32,
    /// When to look at the seams again.
    due: Option<Instant>,
    /// Super went down: when, and where the windows were.
    down: Option<(Instant, Vec<(i64, Rect)>)>,
}

/// A window in the tree.
#[derive(Clone, Debug, PartialEq)]
struct Con {
    id: i64,
    app_id: String,
    rect: Rect,
    floating: bool,
    focused: bool,
    fullscreen: bool,
    /// The layout of what holds it (`splith`, `splitv`, `tabbed`, `stacked`).
    layout: String,
    /// The workspace it is on, and its free area.
    desk: i64,
    area: Rect,
    /// The name of that workspace while another one is shown in its place.
    hidden: Option<String>,
}

impl Con {
    fn lite(&self) -> bool {
        self.app_id.starts_with("lite-") && self.app_id != "lite-polkit-agent"
    }
}

fn rect(v: &Value) -> Rect {
    let g = |k: &str| v["rect"][k].as_i64().unwrap_or(0) as i32;
    (g("x"), g("y"), g("width"), g("height"))
}

/// The windows of every workspace (not the scratchpad's).
fn windows(tree: &Value) -> Vec<Con> {
    fn walk(n: &Value, desk: (i64, Rect, Option<&str>), layout: &str, floating: bool, out: &mut Vec<Con>) {
        for (key, float) in [("nodes", floating), ("floating_nodes", true)] {
            for c in n[key].as_array().into_iter().flatten() {
                if c["pid"].is_null() || c["nodes"].as_array().is_some_and(|k| !k.is_empty()) {
                    walk(c, desk, c["layout"].as_str().unwrap_or(""), float, out);
                    continue;
                }
                out.push(Con {
                    id: c["id"].as_i64().unwrap_or(0),
                    app_id: c["app_id"].as_str().unwrap_or("").to_string(),
                    rect: rect(c),
                    floating: float,
                    focused: c["focused"].as_bool().unwrap_or(false),
                    fullscreen: c["fullscreen_mode"].as_i64().unwrap_or(0) != 0,
                    layout: layout.to_string(),
                    desk: desk.0,
                    area: desk.1,
                    hidden: desk.2.map(str::to_string),
                });
            }
        }
    }
    let mut out = Vec::new();
    for o in tree["nodes"].as_array().into_iter().flatten().filter(|o| o["name"] != "__i3") {
        for w in o["nodes"].as_array().into_iter().flatten().filter(|w| w["type"] == "workspace") {
            let hidden = w["name"].as_str().filter(|_| w["name"] != o["current_workspace"]);
            walk(w, (w["id"].as_i64().unwrap_or(0), rect(w), hidden), w["layout"].as_str().unwrap_or(""), false, &mut out);
        }
    }
    out
}

/// Which way a tile of `w` x `h` is split: the next window goes beside it, or
/// under it when it is taller than wide.
fn along(w: i32, h: i32) -> &'static str {
    if w >= h {
        "splith"
    } else {
        "splitv"
    }
}

/// The command that readies the focused tile for the next window; `None` when it
/// is split that way, or is no tile.
fn split(all: &[Con]) -> Option<String> {
    let c = all.iter().find(|c| c.focused && !c.floating && !c.fullscreen)?;
    let to = along(c.rect.2, c.rect.3);
    (c.layout.starts_with("split") && c.layout != to).then(|| format!("[con_id={}] {to}", c.id))
}

/// The commands that tile the floating Lite windows: each one takes half of the
/// tile before it.
fn tile(all: &[Con]) -> Vec<String> {
    const MARK: &str = "_lite_tile";
    let mut desks: Vec<i64> = all.iter().map(|c| c.desk).collect();
    desks.sort_unstable();
    desks.dedup();
    let mut out = Vec::new();
    for d in desks {
        let mut new: Vec<&Con> = all.iter().filter(|c| c.desk == d && c.floating && c.lite()).collect();
        new.sort_by_key(|c| (c.rect.0, c.rect.1));
        // Beside the largest tile there is.
        let mut last = all.iter().filter(|c| c.desk == d && !c.floating).max_by_key(|c| c.rect.2 as i64 * c.rect.3 as i64).map(|c| (c.id, c.rect.2, c.rect.3));
        for c in new {
            let id = c.id;
            let size = match last {
                None => {
                    out.push(format!("[con_id={id}] floating disable, border none"));
                    (c.area.2, c.area.3)
                }
                Some((l, w, h)) => {
                    let way = along(w, h);
                    out.push(format!("[con_id={l}] mark --add {MARK}, {way}"));
                    out.push(format!("[con_id={id}] floating disable, border none, move container to mark {MARK}"));
                    out.push(format!("unmark {MARK}"));
                    if way == "splith" {
                        (w / 2, h)
                    } else {
                        (w, h / 2)
                    }
                }
            };
            last = Some((id, size.0, size.1));
        }
    }
    out
}

/// Moves `c` to (`x`, `y`). sway puts a window that it moves on the workspace shown
/// at that place: one of a hidden workspace goes back to it.
fn put(c: &Con, x: i32, y: i32) -> String {
    let back = c.hidden.as_ref().map(|n| format!(", move --no-auto-back-and-forth container to workspace {}", sway::quote(n)));
    format!("move absolute position {x} {y}{}", back.unwrap_or_default())
}

/// Floats the tiles again, those with a place where they were.
fn unfold(tiles: &[&Con], places: &HashMap<i64, Rect>) -> Vec<String> {
    tiles
        .iter()
        .map(|c| {
            let float = format!("[con_id={}] floating enable, border none", c.id);
            let Some(&r) = places.get(&c.id).filter(|_| !c.fullscreen) else { return float };
            let (w, h) = (r.2.min(c.area.2), r.3.min(c.area.3));
            let (x, y) = inside((r.0, r.1, w, h), c.area);
            format!("{float}, resize set width {w} px height {h} px, {}", put(c, x, y))
        })
        .collect()
}

/// Places windows that never floated around the middle, one after the other down
/// and to the right.
fn cascade(floated: &[&Con]) -> Vec<String> {
    let mut seen: HashMap<i64, i32> = HashMap::new();
    floated
        .iter()
        .map(|c| {
            let k = seen.entry(c.desk).or_default();
            let step = *k * CASCADE;
            *k += 1;
            let (_, _, w, h) = c.rect;
            let (x, y) = inside((c.area.0 + (c.area.2 - w) / 2 + step, c.area.1 + (c.area.3 - h) / 2 + step, w, h), c.area);
            format!("[con_id={}] {}", c.id, put(c, x, y))
        })
        .collect()
}

/// Where `r` stands so that `area` holds it, or its top left corner.
fn inside(r: Rect, area: Rect) -> (i32, i32) {
    let at = |v: i32, from: i32, room: i32| v.min(from + room).max(from);
    (at(r.0, area.0, area.2 - r.2), at(r.1, area.1, area.3 - r.3))
}

impl Tiler {
    pub fn new(ipc: Option<&mut Ipc>, s: &Settings) -> Tiler {
        let mut t = Tiler::default();
        if let Some(ipc) = ipc {
            (t.on, t.gap) = (s.tiling, s.gap);
            if t.on {
                t.stir();
            }
            t.configure(ipc);
        }
        t
    }

    /// The part sway forgets when it reads its config again: the rule for new
    /// windows, and the gap.
    pub fn configure(&mut self, ipc: &mut Ipc) {
        if self.on || self.rules > 0 {
            self.rules += 1;
            // A comment in the pattern makes each rule a new one: the last one wins.
            let n = format!("{}-{}", std::process::id(), self.rules);
            let how = if self.on { "disable" } else { "enable" };
            ipc.command(&format!("for_window [app_id=\"{APPS}(?#{n})\"] \"floating {how}, border none\""));
        }
        if let Some(g) = self.gap {
            ipc.command(&format!("gaps inner {g}"));
            ipc.command(&format!("gaps inner all set {g}"));
        }
    }

    /// The settings changed.
    pub fn apply(&mut self, ipc: &mut Ipc, s: &Settings) {
        let switched = self.on != s.tiling;
        if !switched && self.gap == s.gap {
            return;
        }
        self.stir();
        (self.on, self.gap) = (s.tiling, s.gap);
        self.configure(ipc);
        if !switched {
            return;
        }
        let Some(all) = ipc.tree().map(|t| windows(&t)) else { return };
        let focused = all.iter().find(|c| c.focused).map(|c| c.id);
        if self.on {
            self.places = all.iter().filter(|c| c.floating && c.lite() && !c.fullscreen).map(|c| (c.id, c.rect)).collect();
            ipc.command(&tile(&all).join("; "));
        } else {
            // One command, so one change of the screen: a tile that grew when its
            // neighbour left would answer with that size after it floats, and sway
            // would keep it.
            let tiles: Vec<&Con> = all.iter().filter(|c| !c.floating && c.lite()).collect();
            ipc.command(&unfold(&tiles, &self.places).join("; "));
            // The others float at the size they opened with, known only now.
            let new: Vec<i64> = tiles.iter().map(|c| c.id).filter(|id| !self.places.contains_key(id)).collect();
            if !new.is_empty() {
                let now = ipc.tree().map(|t| windows(&t)).unwrap_or_default();
                let now: Vec<&Con> = now.iter().filter(|c| new.contains(&c.id) && !c.fullscreen).collect();
                ipc.command(&cascade(&now).join("; "));
            }
            self.places.clear();
        }
        if all.iter().any(|c| c.app_id == BROWSER) {
            bus::send(BROWSER, if self.on { "tiled on" } else { "tiled off" });
        }
        if let Some(id) = focused {
            ipc.command(&format!("[con_id={id}] focus"));
        }
        self.split(ipc);
    }

    /// A window event (`change`) of the window `con` of `app_id`.
    pub fn event(&mut self, ipc: &mut Ipc, change: &str, con: i64, app_id: &str) {
        // Qt does not tell the browser that it is a tile: the bar does.
        if app_id == BROWSER && matches!(change, "new" | "floating") {
            let tiled = ipc.tree().map(|t| windows(&t)).unwrap_or_default().iter().any(|c| c.id == con && !c.floating);
            bus::send(BROWSER, if tiled { "tiled on" } else { "tiled off" });
        }
        if !self.on {
            return;
        }
        if matches!(change, "new" | "close" | "focus" | "move" | "floating" | "fullscreen_mode") {
            self.stir();
        }
        match change {
            "close" => {
                self.places.remove(&con);
            }
            // sway gives a window that changes sides the border it had before.
            "floating" => {
                if app_id.starts_with("lite-") {
                    ipc.command(&format!("[con_id={con}] border none"));
                }
                self.split(ipc);
            }
            "focus" | "move" => self.split(ipc),
            _ => {}
        }
    }

    /// The tiles may stand elsewhere: their seams are looked at soon.
    pub fn stir(&mut self) {
        self.due = Some(Instant::now() + SETTLE);
    }

    /// Another workspace is shown, or the screen changed.
    pub fn moved(&mut self) {
        if self.on {
            self.stir();
        }
    }

    pub fn wake_in(&self) -> Option<Duration> {
        self.due.map(|d| d.saturating_duration_since(Instant::now()))
    }

    /// The seams, when they are to be looked at.
    pub fn seams(&mut self, ipc: &mut Ipc) -> Option<Vec<Seam>> {
        self.due.take_if(|d| *d <= Instant::now())?;
        Some(if self.on { ipc.tree().map(|t| seams::seams(&t)).unwrap_or_default() } else { Vec::new() })
    }

    /// The config's Super bindings (`nop lite-super down`, `up`). True for a tap: it
    /// went down and up, and no window changed its place or size meanwhile.
    pub fn super_key(&mut self, ipc: &mut Ipc, command: &str) -> bool {
        let places = |ipc: &mut Ipc| -> Vec<(i64, Rect)> { ipc.tree().map(|t| windows(&t)).unwrap_or_default().iter().map(|c| (c.id, c.rect)).collect() };
        match command.strip_prefix("nop lite-super ").map(str::trim) {
            Some("down") => {
                self.down = Some((Instant::now(), places(ipc)));
                false
            }
            Some("up") => {
                let Some((at, before)) = self.down.take() else { return true };
                let now = places(ipc);
                if tapped(self.on, at.elapsed(), &before, &now) {
                    return true;
                }
                // sway tells nothing of a resize with the mouse.
                self.moved();
                self.split(ipc);
                false
            }
            _ => false,
        }
    }

    /// Readies the focused tile for the next window.
    pub fn split(&mut self, ipc: &mut Ipc) {
        if !self.on {
            return;
        }
        if let Some(c) = ipc.tree().and_then(|t| split(&windows(&t))) {
            ipc.command(&c);
        }
    }
}

/// Whether Super held for `held` was a tap, by the windows' places before and after.
fn tapped(tiling: bool, held: Duration, before: &[(i64, Rect)], now: &[(i64, Rect)]) -> bool {
    let moved = before.iter().any(|(id, r)| now.iter().any(|(i, n)| i == id && n != r));
    !moved && !(tiling && held > TAP)
}

/// `lite-bar tiling on|off|toggle`: the setting, for a key; the running bar
/// follows it. The exit code.
pub fn command(what: &str) -> i32 {
    let mut s = Settings::load();
    s.tiling = match what {
        "on" => true,
        "off" => false,
        "toggle" => !s.tiling,
        _ => {
            eprintln!("usage: lite-bar tiling on|off|toggle");
            return 2;
        }
    };
    s.save();
    bus::settings_changed();
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn con(id: i64, rect: Rect, floating: bool) -> Con {
        Con { id, app_id: "lite-notes".into(), rect, floating, focused: false, fullscreen: false, layout: "splith".into(), desk: 1, area: (0, 30, 1000, 600), hidden: None }
    }

    #[test]
    fn reads_the_tree() {
        let tree: Value = serde_json::from_str(
            r#"{"nodes":[
              {"name":"__i3","nodes":[{"type":"workspace","id":9,"nodes":[],"floating_nodes":[{"id":8,"pid":1,"app_id":"foot","nodes":[]}]}]},
              {"name":"eDP-1","current_workspace":"3","nodes":[{"type":"workspace","id":2,"name":"2","layout":"splith","rect":{"x":0,"y":30,"width":1000,"height":600},
                "nodes":[{"id":3,"layout":"splitv","nodes":[{"id":4,"pid":5,"app_id":"lite-files","focused":true,"nodes":[],"rect":{"x":0,"y":30,"width":500,"height":600}}]}],
                "floating_nodes":[{"id":6,"pid":7,"app_id":"lite-notes","nodes":[],"rect":{"x":50,"y":60,"width":300,"height":200}}]}]}]}"#,
        )
        .unwrap();
        let w = windows(&tree);
        assert_eq!(w.iter().map(|c| (c.id, c.floating, c.desk)).collect::<Vec<_>>(), [(4, false, 2), (6, true, 2)]);
        assert_eq!((w[0].layout.as_str(), w[0].area), ("splitv", (0, 30, 1000, 600)));
        assert_eq!(w[0].hidden.as_deref(), Some("2"));
        // 500 x 600 is taller than wide and split that way already.
        assert_eq!(split(&w), None);
    }

    #[test]
    fn the_focused_tile_is_split_along_its_longer_side() {
        let mut c = con(4, (0, 0, 300, 600), false);
        assert_eq!(split(std::slice::from_ref(&c)), None);
        c.focused = true;
        assert_eq!(split(std::slice::from_ref(&c)).as_deref(), Some("[con_id=4] splitv"));
        c.floating = true;
        assert_eq!(split(std::slice::from_ref(&c)), None);
        (c.floating, c.layout) = (false, "tabbed".into());
        assert_eq!(split(&[c]), None);
    }

    #[test]
    fn open_windows_become_tiles_left_to_right() {
        let other = Con { app_id: "lite-polkit-agent".into(), ..con(7, (0, 0, 10, 10), true) };
        let all = [con(1, (400, 50, 300, 200), true), con(2, (20, 50, 300, 200), true), con(3, (500, 50, 300, 200), true), other];
        let c = tile(&all);
        assert_eq!(c[0], "[con_id=2] floating disable, border none");
        // 1000 x 600 splits across, its half of 500 x 600 down.
        assert_eq!(c[1], "[con_id=2] mark --add _lite_tile, splith");
        assert!(c[2].starts_with("[con_id=1] floating disable") && c[2].ends_with("move container to mark _lite_tile"));
        assert_eq!(c[4], "[con_id=1] mark --add _lite_tile, splitv");
        assert!(!c.iter().any(|c| c.contains("con_id=7")));
    }

    #[test]
    fn super_held_to_drag_a_window_is_no_tap() {
        let (quick, slow) = (Duration::from_millis(120), Duration::from_secs(2));
        let was = [(1, (0, 0, 300, 200)), (2, (300, 0, 300, 200))];
        assert!(tapped(false, quick, &was, &was) && tapped(false, slow, &was, &was));
        assert!(!tapped(false, quick, &was, &[(1, (9, 0, 300, 200)), (2, (300, 0, 300, 200))]));
        // A window that came or went is nobody's drag.
        assert!(tapped(false, quick, &was, &[(2, (300, 0, 300, 200)), (3, (0, 0, 9, 9))]));
        // A tile on its way shows no change yet.
        assert!(tapped(true, quick, &was, &was) && !tapped(true, slow, &was, &was));
    }

    #[test]
    fn windows_go_back_to_their_places_or_cascade() {
        let tiles = [con(1, (0, 30, 500, 600), false), con(2, (500, 30, 500, 600), false)];
        let places = HashMap::from([(1, (20, 40, 400, 700))]);
        let c = unfold(&tiles.iter().collect::<Vec<_>>(), &places);
        assert_eq!(c[0], "[con_id=1] floating enable, border none, resize set width 400 px height 600 px, move absolute position 20 30");
        assert_eq!(c[1], "[con_id=2] floating enable, border none");
        let new = [con(2, (0, 0, 300, 200), true), con(3, (0, 0, 2000, 200), true)];
        let c = cascade(&new.iter().collect::<Vec<_>>());
        assert_eq!(c[0], "[con_id=2] move absolute position 350 230");
        // On a workspace that is not shown: it stays there.
        let away = Con { hidden: Some("my 2".into()), ..con(1, (0, 0, 300, 200), false) };
        assert!(unfold(&[&away], &places)[0].ends_with(r#" 20 30, move --no-auto-back-and-forth container to workspace "my 2""#));
        // Wider than the screen: from its edge.
        assert_eq!(c[1], "[con_id=3] move absolute position 0 258");
    }
}
