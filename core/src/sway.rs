//! A minimal sway IPC client: the window list (with geometry, for the dock's
//! intellihide), commands (focus a window), and a subscribed socket whose events say
//! when to read the list again.

use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;

use serde_json::Value;

const MAGIC: &[u8; 6] = b"i3-ipc";
const RUN_COMMAND: u32 = 0;
const GET_WORKSPACES: u32 = 1;
const SUBSCRIBE: u32 = 2;
const GET_OUTPUTS: u32 = 3;
const GET_TREE: u32 = 4;
const GET_INPUTS: u32 = 100;
/// Event types of a subscribed socket ([`Ipc::drain_each`]).
pub const EVENT_WORKSPACE: u32 = 0x8000_0000;
pub const EVENT_OUTPUT: u32 = 0x8000_0001;
pub const EVENT_WINDOW: u32 = 0x8000_0003;
pub const EVENT_BINDING: u32 = 0x8000_0005;

#[derive(Clone, Debug)]
pub struct Win {
    pub id: i64,
    pub app_id: String,
    /// The window's title (sway's `name`).
    pub title: String,
    pub rect: (i32, i32, i32, i32),
    pub focused: bool,
    pub visible: bool,
    pub fullscreen: bool,
    pub floating: bool,
    /// Its name for programs that capture windows (ext-foreign-toplevel-list; sway
    /// 1.11 and later, else empty).
    pub handle: String,
}

pub struct Ipc {
    cmd: UnixStream,
    pub events: UnixStream,
    buf: Vec<u8>,
}

fn socket_path() -> Option<String> {
    if let Ok(p) = std::env::var("SWAYSOCK") {
        return Some(p);
    }
    let dir = std::env::var("XDG_RUNTIME_DIR").ok()?;
    std::fs::read_dir(&dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("sway-ipc.")))
        .map(|p| p.to_string_lossy().to_string())
}

fn send(s: &mut UnixStream, ty: u32, payload: &str) -> io::Result<()> {
    let mut msg = Vec::with_capacity(14 + payload.len());
    msg.extend_from_slice(MAGIC);
    msg.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    msg.extend_from_slice(&ty.to_le_bytes());
    msg.extend_from_slice(payload.as_bytes());
    s.write_all(&msg)
}

fn recv(s: &mut UnixStream) -> io::Result<(u32, Vec<u8>)> {
    let mut head = [0u8; 14];
    s.read_exact(&mut head)?;
    let len = u32::from_le_bytes(head[6..10].try_into().unwrap()) as usize;
    let ty = u32::from_le_bytes(head[10..14].try_into().unwrap());
    let mut body = vec![0u8; len];
    s.read_exact(&mut body)?;
    Ok((ty, body))
}

/// The windows of a tree ([`Ipc::tree`]).
pub fn windows_in(tree: &Value) -> Vec<Win> {
    let mut out = Vec::new();
    walk(tree, &mut out);
    out
}

/// The app id of the window in use: the last one with the focus on the workspace in use,
/// also while a panel has the keyboard. `None`: that workspace is empty.
pub fn window_in_use(tree: &Value) -> Option<String> {
    let mut node = tree;
    while let Some(id) = node["focus"].get(0).and_then(Value::as_i64) {
        let children = ["nodes", "floating_nodes"].into_iter().filter_map(|k| node[k].as_array()).flatten();
        node = children.into_iter().find(|c| c["id"].as_i64() == Some(id))?;
    }
    windows_in(node).pop().map(|w| w.app_id)
}

/// [`window_in_use`], asked now.
pub fn in_use_now() -> Option<String> {
    window_in_use(&Ipc::connect_to("[]")?.tree()?)
}

fn walk(node: &Value, out: &mut Vec<Win>) {
    let is_window = node.get("pid").is_some_and(|p| !p.is_null())
        && matches!(node.get("type").and_then(Value::as_str), Some("con") | Some("floating_con"));
    if is_window {
        let r = &node["rect"];
        let g = |k: &str| r.get(k).and_then(Value::as_i64).unwrap_or(0) as i32;
        out.push(Win {
            id: node["id"].as_i64().unwrap_or(0),
            app_id: node
                .get("app_id")
                .and_then(Value::as_str)
                .or_else(|| node.pointer("/window_properties/class").and_then(Value::as_str))
                .unwrap_or("")
                .to_string(),
            title: node.get("name").and_then(Value::as_str).unwrap_or("").to_string(),
            rect: (g("x"), g("y"), g("width"), g("height")),
            focused: node["focused"].as_bool().unwrap_or(false),
            visible: node["visible"].as_bool().unwrap_or(false),
            fullscreen: node["fullscreen_mode"].as_i64().unwrap_or(0) != 0,
            floating: node["type"].as_str() == Some("floating_con"),
            handle: node.get("foreign_toplevel_identifier").and_then(Value::as_str).unwrap_or("").to_string(),
        });
    }
    for key in ["nodes", "floating_nodes"] {
        if let Some(children) = node.get(key).and_then(Value::as_array) {
            for c in children {
                walk(c, out);
            }
        }
    }
}

/// A window event's change (`focus`, `close`, `fullscreen_mode`, `title`...) and
/// its window.
pub fn window_event(body: &[u8]) -> Option<(String, Win)> {
    let v: Value = serde_json::from_slice(body).ok()?;
    let change = v.get("change")?.as_str()?.to_string();
    let mut out = Vec::new();
    walk(v.get("container")?, &mut out);
    out.into_iter().next().map(|w| (change, w))
}

/// A workspace, as sway's `get_workspaces` reports it.
#[derive(Clone, Debug, PartialEq)]
pub struct Workspace {
    /// Its number (-1 for a named workspace without one).
    pub num: i32,
    pub name: String,
    pub focused: bool,
    pub visible: bool,
    pub urgent: bool,
    /// Whether it holds windows (tiled or floating).
    pub windows: bool,
}

/// The workspaces in a `get_workspaces` reply, by number.
pub fn parse_workspaces(body: &[u8]) -> Vec<Workspace> {
    let Ok(Value::Array(list)) = serde_json::from_slice::<Value>(body) else { return Vec::new() };
    let mut out: Vec<Workspace> = list
        .iter()
        .map(|w| Workspace {
            num: w["num"].as_i64().unwrap_or(-1) as i32,
            name: w["name"].as_str().unwrap_or("").to_string(),
            focused: w["focused"].as_bool().unwrap_or(false),
            visible: w["visible"].as_bool().unwrap_or(false),
            urgent: w["urgent"].as_bool().unwrap_or(false),
            windows: w["focus"].as_array().is_some_and(|f| !f.is_empty()),
        })
        .collect();
    out.sort_by_key(|w| if w.num < 0 { i32::MAX } else { w.num });
    out
}

/// One request on a connection of its own, for a one-shot process (a
/// gesture's step): the reply's body.
fn request_once(ty: u32, payload: &str) -> Option<Vec<u8>> {
    let mut s = UnixStream::connect(socket_path()?).ok()?;
    send(&mut s, ty, payload).ok()?;
    recv(&mut s).ok().map(|(_, body)| body)
}

/// The workspaces now, without a subscribed connection.
pub fn workspaces_now() -> Vec<Workspace> {
    request_once(GET_WORKSPACES, "").map(|b| parse_workspaces(&b)).unwrap_or_default()
}

/// A screen as sway reports it (`get_outputs`).
#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub name: String,
    /// Make and model (`Apple Computer Inc Color LCD`), empty when unknown.
    pub model: String,
    /// The current mode in device pixels, and its refresh rate in Hz.
    pub width: u32,
    pub height: u32,
    pub refresh: f32,
    pub scale: f32,
    pub focused: bool,
}

/// The active outputs in a `get_outputs` reply (those with a mode).
pub fn parse_outputs(body: &[u8]) -> Vec<Output> {
    let Ok(Value::Array(list)) = serde_json::from_slice::<Value>(body) else { return Vec::new() };
    list.iter()
        .filter(|o| o["active"].as_bool() == Some(true) && mode_width(o) > 0)
        .map(|o| {
            let m = &o["current_mode"];
            let model = [o["make"].as_str().unwrap_or(""), o["model"].as_str().unwrap_or("")].iter().filter(|s| !s.is_empty() && **s != "Unknown").copied().collect::<Vec<_>>().join(" ");
            Output {
                name: o["name"].as_str().unwrap_or("").to_string(),
                model,
                width: m["width"].as_u64().unwrap_or(0) as u32,
                height: m["height"].as_u64().unwrap_or(0) as u32,
                refresh: m["refresh"].as_f64().unwrap_or(0.0) as f32 / 1000.0,
                scale: o["scale"].as_f64().unwrap_or(1.0) as f32,
                focused: o["focused"].as_bool().unwrap_or(false),
            }
        })
        .collect()
}

/// The active outputs now, without a subscribed connection.
pub fn outputs_now() -> Vec<Output> {
    request_once(GET_OUTPUTS, "").map(|b| parse_outputs(&b)).unwrap_or_default()
}

/// The `get_outputs` reply as it is ([`crate::displays`] reads it).
pub fn outputs_raw() -> Option<Vec<u8>> {
    request_once(GET_OUTPUTS, "")
}

/// The floating windows on screen and their places: container id and rectangle.
pub fn floating_places() -> Vec<(i64, (i32, i32, i32, i32))> {
    let Some(tree) = request_once(GET_TREE, "").and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else { return Vec::new() };
    let mut v = Vec::new();
    walk(&tree, &mut v);
    v.into_iter().filter(|w| w.floating && w.visible && !w.fullscreen).map(|w| (w.id, w.rect)).collect()
}

/// Puts floating windows back where [`floating_places`] found them.
pub fn place_floating(places: &[(i64, (i32, i32, i32, i32))]) {
    if places.is_empty() {
        return;
    }
    let one = |(id, r): &(i64, (i32, i32, i32, i32))| format!("[con_id={id}] resize set width {} px height {} px, move absolute position {} {}", r.2, r.3, r.0, r.1);
    run_once(&places.iter().map(one).collect::<Vec<_>>().join("; "));
}

/// After a screen got smaller: brings the floating windows on screen inside the
/// free area they are on, smaller where they must be.
pub fn fit_floating() {
    let Some(mut ipc) = Ipc::connect_to("[]") else { return };
    let areas: Vec<_> = ipc.free_areas().into_iter().map(|a| a.1).collect();
    let moved: Vec<_> = floating_places().into_iter().filter_map(|(id, r)| fitted(r, &areas).map(|to| (id, to))).collect();
    place_floating(&moved);
}

/// Where window `r` goes to lie inside one of `areas` (the one its middle is on or
/// nearest to); `None` when it already does.
fn fitted(r: (i32, i32, i32, i32), areas: &[(i32, i32, i32, i32)]) -> Option<(i32, i32, i32, i32)> {
    let mid = (r.0 + r.2 / 2, r.1 + r.3 / 2);
    let off = |v: i32, p: i32, l: i32| (p - v).max(v - p - l).max(0);
    let a = areas.iter().min_by_key(|a| off(mid.0, a.0, a.2) + off(mid.1, a.1, a.3))?;
    let (w, h) = (r.2.min(a.2), r.3.min(a.3));
    let to = (r.0.clamp(a.0, a.0 + a.2 - w), r.1.clamp(a.1, a.1 + a.3 - h), w, h);
    (to != r).then_some(to)
}

/// A name as sway's commands take it.
pub fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Runs a sway command without a subscribed connection.
pub fn run_once(c: &str) -> bool {
    request_once(RUN_COMMAND, c).is_some()
}

/// sway's list of input devices, as JSON.
pub fn inputs_raw() -> Option<Vec<u8>> {
    request_once(GET_INPUTS, "")
}

/// Runs sway commands; true when sway accepted every one of them.
pub fn run_checked(c: &str) -> bool {
    let Some(body) = request_once(RUN_COMMAND, c) else { return false };
    let Ok(Value::Array(list)) = serde_json::from_slice::<Value>(&body) else { return false };
    for e in list.iter().filter(|r| r["success"].as_bool() != Some(true)) {
        eprintln!("sway: {}", e["error"].as_str().unwrap_or("a command was refused"));
    }
    list.iter().all(|r| r["success"].as_bool() == Some(true))
}

/// The command of the key binding that ran (a binding event).
pub fn binding_command(body: &[u8]) -> Option<String> {
    let v: Value = serde_json::from_slice(body).ok()?;
    Some(v.get("binding")?.get("command")?.as_str()?.to_string())
}

/// A workspace event's change (`focus`, `init`, `empty`...).
pub fn workspace_change(body: &[u8]) -> Option<String> {
    let v: Value = serde_json::from_slice(body).ok()?;
    Some(v.get("change")?.as_str()?.to_string())
}

/// A workspace with its windows, as the overview shows it.
#[derive(Clone, Debug)]
pub struct Desk {
    /// Its number (-1 for a named workspace without one).
    pub num: i32,
    pub name: String,
    pub output: String,
    pub focused: bool,
    /// Shown on its output now.
    pub visible: bool,
    /// Its windows, the tiled ones first, the floating ones from the lowest up.
    pub windows: Vec<Win>,
}

/// The workspaces of a `get_tree` reply, with what `get_workspaces` says of each.
pub fn parse_desks(tree: &[u8], workspaces: &[Workspace]) -> Vec<Desk> {
    let Ok(tree) = serde_json::from_slice::<Value>(tree) else { return Vec::new() };
    let mut out = Vec::new();
    for o in tree["nodes"].as_array().into_iter().flatten() {
        for w in o["nodes"].as_array().into_iter().flatten().filter(|w| w["type"] == "workspace") {
            let name = w["name"].as_str().unwrap_or("").to_string();
            // The scratchpad's workspace is in no list.
            let Some(info) = workspaces.iter().find(|i| i.name == name) else { continue };
            let mut windows = Vec::new();
            walk(w, &mut windows);
            out.push(Desk { num: info.num, name, output: o["name"].as_str().unwrap_or("").to_string(), focused: info.focused, visible: info.visible, windows });
        }
    }
    out.sort_by_key(|d| if d.num < 0 { i32::MAX } else { d.num });
    out
}

/// The window after the focused one (before it with `back`) on its workspace, around
/// the ends; the first one when none has the focus. `None` with nowhere to go.
pub fn next_window(desks: &[Desk], back: bool) -> Option<i64> {
    let list = &desks.iter().find(|d| d.focused)?.windows;
    let at = list.iter().position(|w| w.focused);
    let n = list.len();
    let next = match at {
        Some(_) if n < 2 => return None,
        Some(i) => (i + if back { n - 1 } else { 1 }) % n,
        None if n == 0 => return None,
        None => 0,
    };
    Some(list[next].id)
}

/// Gives the focus to the next window of the workspace (Alt+Tab).
pub fn cycle_focus(back: bool) {
    let Some(mut ipc) = Ipc::connect_to("[]") else { return };
    let desks = ipc.desks();
    if let Some(id) = next_window(&desks, back) {
        // A fullscreen window would stay above the one that takes the focus.
        let full = desks.iter().filter(|d| d.focused).flat_map(|d| &d.windows).any(|w| w.focused && w.fullscreen);
        ipc.command(&format!("{}[con_id={id}] focus", if full { "fullscreen disable; " } else { "" }));
    }
}

impl Ipc {
    /// Every workspace with its windows.
    pub fn desks(&mut self) -> Vec<Desk> {
        let ws = self.workspaces();
        if send(&mut self.cmd, GET_TREE, "").is_err() {
            return Vec::new();
        }
        recv(&mut self.cmd).map(|(_, body)| parse_desks(&body, &ws)).unwrap_or_default()
    }

    pub fn connect() -> Option<Ipc> {
        let path = socket_path()?;
        let cmd = UnixStream::connect(&path).ok()?;
        let mut events = UnixStream::connect(&path).ok()?;
        send(&mut events, SUBSCRIBE, r#"["window","workspace"]"#).ok()?;
        recv(&mut events).ok()?;
        events.set_nonblocking(true).ok()?;
        Some(Ipc { cmd, events, buf: Vec::new() })
    }

    /// A connection subscribed to `events` only (a JSON list, `["workspace"]`).
    pub fn connect_to(events: &str) -> Option<Ipc> {
        let path = socket_path()?;
        let cmd = UnixStream::connect(&path).ok()?;
        let mut ev = UnixStream::connect(&path).ok()?;
        send(&mut ev, SUBSCRIBE, events).ok()?;
        recv(&mut ev).ok()?;
        ev.set_nonblocking(true).ok()?;
        Some(Ipc { cmd, events: ev, buf: Vec::new() })
    }

    /// The workspaces, by number.
    pub fn workspaces(&mut self) -> Vec<Workspace> {
        if send(&mut self.cmd, GET_WORKSPACES, "").is_err() {
            return Vec::new();
        }
        recv(&mut self.cmd).map(|(_, body)| parse_workspaces(&body)).unwrap_or_default()
    }

    /// The visible workspaces' free areas (layout pixels, the output less
    /// the bars' exclusive zones), with their output's name; the focused
    /// one first.
    pub fn free_areas(&mut self) -> Vec<(String, (i32, i32, i32, i32))> {
        let Some(list) = send(&mut self.cmd, GET_WORKSPACES, "").ok().and_then(|_| recv(&mut self.cmd).ok()).and_then(|(_, b)| serde_json::from_slice::<Value>(&b).ok()) else {
            return Vec::new();
        };
        let g = |o: &Value, k: &str| o.pointer(&format!("/rect/{k}")).and_then(Value::as_i64).unwrap_or(0) as i32;
        let mut v: Vec<(bool, String, (i32, i32, i32, i32))> = list
            .as_array()
            .into_iter()
            .flatten()
            .filter(|w| w["visible"].as_bool() == Some(true) && g(w, "width") > 0)
            .map(|w| (w["focused"].as_bool() != Some(true), w["output"].as_str().unwrap_or("").to_string(), (g(w, "x"), g(w, "y"), g(w, "width"), g(w, "height"))))
            .collect();
        v.sort_by_key(|w| w.0);
        v.into_iter().map(|w| (w.1, w.2)).collect()
    }

    /// The focused output's layout rectangle (logical pixels): where a new
    /// layer surface without an output goes.
    pub fn focused_output(&mut self) -> Option<(i32, i32, i32, i32)> {
        let name = self.free_areas().into_iter().next()?.0;
        let outs = self.outputs();
        outs.iter().find(|o| o.0 == name).or(outs.first()).map(|o| o.1)
    }

    /// The whole tree (`get_tree`): outputs, workspaces, containers.
    pub fn tree(&mut self) -> Option<Value> {
        send(&mut self.cmd, GET_TREE, "").ok()?;
        serde_json::from_slice(&recv(&mut self.cmd).ok()?.1).ok()
    }

    pub fn command(&mut self, c: &str) {
        if send(&mut self.cmd, RUN_COMMAND, c).is_ok() {
            let _ = recv(&mut self.cmd);
        }
    }

    /// Turns off outputs that sway reports active but with no mode (0x0).
    /// Some dual-GPU laptops (Apple gmux) expose the second GPU's eDP that
    /// way; left on, it takes the focus and layer surfaces open on it, so the
    /// real panel stays black. Returns the names it disabled.
    pub fn disable_phantom_outputs(&mut self) -> Vec<String> {
        let mut off = Vec::new();
        if send(&mut self.cmd, GET_OUTPUTS, "").is_err() {
            return off;
        }
        let Ok((_, body)) = recv(&mut self.cmd) else { return off };
        let Ok(outs) = serde_json::from_slice::<Value>(&body) else { return off };
        let list = outs.as_array().cloned().unwrap_or_default();
        let real = list.iter().filter(|o| o["active"].as_bool() == Some(true) && mode_width(o) > 0).count();
        if real == 0 {
            return off;
        }
        for o in &list {
            if o["active"].as_bool() == Some(true) && mode_width(o) == 0 {
                if let Some(name) = o["name"].as_str() {
                    self.command(&format!("output \"{name}\" disable"));
                    off.push(name.to_string());
                }
            }
        }
        off
    }

    /// Size of the focused output (logical pixels), or of the first active one.
    pub fn output_size(&mut self) -> Option<(u32, u32)> {
        send(&mut self.cmd, GET_OUTPUTS, "").ok()?;
        let (_, body) = recv(&mut self.cmd).ok()?;
        let outs: Value = serde_json::from_slice(&body).ok()?;
        let list = outs.as_array()?;
        let active: Vec<&Value> = list.iter().filter(|o| o["active"].as_bool().unwrap_or(false)).collect();
        let o = active.iter().find(|o| o["focused"].as_bool().unwrap_or(false)).or(active.first())?;
        let w = o.pointer("/rect/width")?.as_u64()? as u32;
        let h = o.pointer("/rect/height")?.as_u64()? as u32;
        Some((w, h))
    }

    /// The active outputs: name, layout rectangle (logical pixels) and scale.
    pub fn outputs(&mut self) -> Vec<(String, (i32, i32, i32, i32), f64)> {
        let Some(list) = send(&mut self.cmd, GET_OUTPUTS, "").ok().and_then(|_| recv(&mut self.cmd).ok()).and_then(|(_, b)| serde_json::from_slice::<Value>(&b).ok()) else {
            return Vec::new();
        };
        let g = |o: &Value, k: &str| o.pointer(&format!("/rect/{k}")).and_then(Value::as_i64).unwrap_or(0) as i32;
        list.as_array()
            .into_iter()
            .flatten()
            .filter(|o| o["active"].as_bool() == Some(true) && g(o, "width") > 0)
            .map(|o| (o["name"].as_str().unwrap_or("").to_string(), (g(o, "x"), g(o, "y"), g(o, "width"), g(o, "height")), o["scale"].as_f64().unwrap_or(1.0)))
            .collect()
    }

    pub fn windows(&mut self) -> Vec<Win> {
        self.tree().map(|t| windows_in(&t)).unwrap_or_default()
    }

    /// Reads whatever events arrived. Returns whether there was at least one, and
    /// false with `alive = false` when sway closed the socket.
    pub fn drain_events(&mut self) -> (bool, bool) {
        self.drain(|_| true)
    }

    /// Like [`Ipc::drain_events`], but true only when the focus moved (to another
    /// window, or the same one clicked again, or another workspace).
    pub fn drain_focus(&mut self) -> (bool, bool) {
        self.drain(|body| serde_json::from_slice::<Value>(body).is_ok_and(|v| v["change"] == "focus"))
    }

    /// Reads whatever events arrived and hands each one to `each` with its type
    /// (`EVENT_WINDOW`, `EVENT_WORKSPACE`) and its JSON body. False when sway
    /// closed the socket.
    pub fn drain_each(&mut self, mut each: impl FnMut(u32, &[u8])) -> bool {
        let mut chunk = [0u8; 8192];
        let mut alive = true;
        loop {
            match self.events.read(&mut chunk) {
                Ok(0) => {
                    alive = false;
                    break;
                }
                Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(_) => {
                    alive = false;
                    break;
                }
            }
        }
        while self.buf.len() >= 14 {
            let len = u32::from_le_bytes(self.buf[6..10].try_into().unwrap()) as usize;
            let ty = u32::from_le_bytes(self.buf[10..14].try_into().unwrap());
            if self.buf.len() < 14 + len {
                break;
            }
            each(ty, &self.buf[14..14 + len]);
            self.buf.drain(..14 + len);
        }
        alive
    }

    fn drain(&mut self, wanted: impl Fn(&[u8]) -> bool) -> (bool, bool) {
        let mut chunk = [0u8; 8192];
        let mut alive = true;
        loop {
            match self.events.read(&mut chunk) {
                Ok(0) => {
                    alive = false;
                    break;
                }
                Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(_) => {
                    alive = false;
                    break;
                }
            }
        }
        let mut any = false;
        while self.buf.len() >= 14 {
            let len = u32::from_le_bytes(self.buf[6..10].try_into().unwrap()) as usize;
            if self.buf.len() < 14 + len {
                break;
            }
            any |= wanted(&self.buf[14..14 + len]);
            self.buf.drain(..14 + len);
        }
        (any, alive)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_are_brought_inside_the_screen() {
        let a = [(0, 30, 819, 450), (819, 0, 1000, 800)];
        assert_eq!(fitted((100, 60, 300, 300), &a), None);
        assert_eq!(fitted((32, 40, 960, 520), &a), Some((0, 30, 819, 450)));
        assert_eq!(fitted((900, 700, 400, 300), &a), Some((900, 500, 400, 300)));
        assert_eq!(fitted((5000, 5000, 200, 100), &a), Some((1619, 700, 200, 100)));
        assert_eq!(fitted((0, 0, 10, 10), &[]), None);
    }

    #[test]
    fn the_window_in_use_is_known_while_a_panel_has_the_keyboard() {
        let tree = |ws: i64| -> Value {
            serde_json::from_str(&format!(
                r#"{{"id":1,"focus":[2],"nodes":[{{"id":2,"focus":[{ws},3],"nodes":[
                  {{"id":3,"type":"workspace","focus":[7,8],"nodes":[{{"id":8,"type":"con","pid":3,"app_id":"foot","focus":[]}}],
                    "floating_nodes":[{{"id":7,"type":"floating_con","pid":4,"app_id":"lite-music","focused":false,"focus":[]}}]}},
                  {{"id":4,"type":"workspace","focus":[],"nodes":[]}}]}}]}}"#
            ))
            .unwrap()
        };
        assert_eq!(window_in_use(&tree(3)).as_deref(), Some("lite-music"));
        assert_eq!(window_in_use(&tree(4)), None);
        assert_eq!(window_in_use(&Value::Null), None);
    }

    #[test]
    fn desks_hold_their_windows() {
        let ws = parse_workspaces(br#"[{"num":2,"name":"2","focused":false,"visible":false,"focus":[9]},{"num":1,"name":"1","focused":true,"visible":true,"focus":[7]}]"#);
        let tree = br#"{"nodes":[{"name":"__i3","nodes":[{"type":"workspace","name":"__i3_scratch","nodes":[]}]},
            {"name":"eDP-1","nodes":[
              {"type":"workspace","name":"1","nodes":[{"nodes":[{"id":7,"type":"con","pid":3,"app_id":"a","rect":{"x":0,"y":30,"width":5,"height":6}}]}],
               "floating_nodes":[{"id":8,"type":"floating_con","pid":4,"app_id":"b"}]},
              {"type":"workspace","name":"2","nodes":[{"id":9,"type":"con","pid":5,"app_id":"c"}]}]}]}"#;
        let d = parse_desks(tree, &ws);
        assert_eq!(d.iter().map(|d| (d.num, d.windows.iter().map(|w| w.id).collect::<Vec<_>>())).collect::<Vec<_>>(), [(1, vec![7, 8]), (2, vec![9])]);
        assert!(d[0].focused && d[0].visible && d[0].output == "eDP-1");
        assert_eq!(d[0].windows[0].rect, (0, 30, 5, 6));
        // Around the ends of the focused workspace only.
        let mut d = d;
        assert_eq!(next_window(&d, false), Some(7));
        d[0].windows[1].focused = true;
        assert_eq!((next_window(&d, false), next_window(&d, true)), (Some(7), Some(7)));
        d[0].windows.truncate(1);
        d[0].windows[0].focused = true;
        assert_eq!(next_window(&d, false), None);
        assert_eq!(next_window(&[], false), None);
    }

    #[test]
    fn parses_workspaces() {
        let body = br#"[{"num":3,"name":"3","focused":false,"visible":false,"urgent":true,"focus":[]},
            {"num":1,"name":"1","focused":true,"visible":true,"urgent":false,"focus":[7,9]},
            {"num":-1,"name":"web","focused":false,"visible":false,"urgent":false,"focus":[4]}]"#;
        let w = parse_workspaces(body);
        assert_eq!(w.iter().map(|w| w.num).collect::<Vec<_>>(), [1, 3, -1]);
        assert!(w[0].focused && w[0].windows);
        assert!(w[1].urgent && !w[1].windows);
        assert_eq!(w[2].name, "web");
        assert!(parse_workspaces(b"{}").is_empty());
    }
}

/// The width of an output's current mode, 0 when it has none.
fn mode_width(o: &Value) -> u64 {
    o.pointer("/current_mode/width").and_then(Value::as_u64).unwrap_or(0)
}

#[cfg(test)]
mod phantom_tests {
    use super::*;

    #[test]
    fn mode_width_reads_zero_and_real_modes() {
        let phantom: Value = serde_json::from_str(r#"{"name":"eDP-2","active":true,"current_mode":{"width":0,"height":0}}"#).unwrap();
        let panel: Value = serde_json::from_str(r#"{"name":"eDP-1","active":true,"current_mode":{"width":3072,"height":1920}}"#).unwrap();
        let none: Value = serde_json::from_str(r#"{"name":"HDMI-A-1","active":false}"#).unwrap();
        assert_eq!(mode_width(&phantom), 0);
        assert_eq!(mode_width(&panel), 3072);
        assert_eq!(mode_width(&none), 0);
    }

    #[test]
    fn outputs_keep_active_screens_with_a_mode() {
        let body = br#"[{"name":"eDP-1","make":"Apple Computer Inc","model":"Color LCD","active":true,"focused":true,"scale":2.0,"current_mode":{"width":3072,"height":1920,"refresh":60000}},
            {"name":"eDP-2","make":"Unknown","model":"Unknown","active":true,"current_mode":{"width":0,"height":0}},
            {"name":"HDMI-A-1","active":false}]"#;
        let o = parse_outputs(body);
        assert_eq!(o.len(), 1);
        assert_eq!((o[0].name.as_str(), o[0].model.as_str(), o[0].width, o[0].height), ("eDP-1", "Apple Computer Inc Color LCD", 3072, 1920));
        assert_eq!((o[0].refresh, o[0].scale, o[0].focused), (60.0, 2.0, true));
    }
}
