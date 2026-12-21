//! A minimal sway IPC client: the window list (with geometry, for the dock's
//! intellihide), commands (focus a window), and a subscribed socket whose events say
//! when to read the list again.

use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;

use serde_json::Value;

const MAGIC: &[u8; 6] = b"i3-ipc";
const RUN_COMMAND: u32 = 0;
const SUBSCRIBE: u32 = 2;
const GET_OUTPUTS: u32 = 3;
const GET_TREE: u32 = 4;

#[derive(Clone, Debug)]
pub struct Win {
    pub id: i64,
    pub app_id: String,
    pub rect: (i32, i32, i32, i32),
    pub focused: bool,
    pub visible: bool,
    pub fullscreen: bool,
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
            rect: (g("x"), g("y"), g("width"), g("height")),
            focused: node["focused"].as_bool().unwrap_or(false),
            visible: node["visible"].as_bool().unwrap_or(false),
            fullscreen: node["fullscreen_mode"].as_i64().unwrap_or(0) != 0,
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

impl Ipc {
    pub fn connect() -> Option<Ipc> {
        let path = socket_path()?;
        let cmd = UnixStream::connect(&path).ok()?;
        let mut events = UnixStream::connect(&path).ok()?;
        send(&mut events, SUBSCRIBE, r#"["window","workspace"]"#).ok()?;
        recv(&mut events).ok()?;
        events.set_nonblocking(true).ok()?;
        Some(Ipc { cmd, events, buf: Vec::new() })
    }

    pub fn command(&mut self, c: &str) {
        if send(&mut self.cmd, RUN_COMMAND, c).is_ok() {
            let _ = recv(&mut self.cmd);
        }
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

    pub fn windows(&mut self) -> Vec<Win> {
        let mut out = Vec::new();
        if send(&mut self.cmd, GET_TREE, "").is_ok() {
            if let Ok((_, body)) = recv(&mut self.cmd) {
                if let Ok(tree) = serde_json::from_slice::<Value>(&body) {
                    walk(&tree, &mut out);
                }
            }
        }
        out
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
