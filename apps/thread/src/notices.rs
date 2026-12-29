//! Notifications: a point that lights up on the thread instead of a box over the
//! screen. The thread stands in for lite-notifications: same messages, same history,
//! same service on the session bus.

use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixDatagram;
use std::path::PathBuf;

use lite_core::bus;

use crate::model;
pub use crate::model::{Entry, Source, Urgency};
use crate::server::{Closed, Incoming, Server};

const APP: &str = "lite-notifications";

/// A socket under another program's name, for messages meant for it.
pub struct Ear {
    sock: UnixDatagram,
    path: PathBuf,
}

impl Ear {
    /// `None` when that program runs.
    pub fn open(name: &str) -> Option<Ear> {
        let path = lite_ui::app::socket_path(name);
        if bus::send(name, "state") {
            return None;
        }
        let _ = std::fs::remove_file(&path);
        let sock = UnixDatagram::bind(&path).ok()?;
        sock.set_nonblocking(true).ok()?;
        Some(Ear { sock, path })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.sock.as_fd()
    }

    pub fn take(&self) -> Vec<String> {
        let mut buf = vec![0u8; 65536];
        std::iter::from_fn(|| self.sock.recv(&mut buf).ok().map(|n| String::from_utf8_lossy(&buf[..n]).into_owned())).collect()
    }
}

impl Drop for Ear {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// What came.
pub enum Came {
    New(Entry),
    Gone,
}

pub struct Notices {
    ear: Option<Ear>,
    server: Option<Server>,
    history: model::History,
    path: PathBuf,
    /// Not looked at yet, oldest first.
    pub fresh: Vec<Entry>,
}

impl Notices {
    pub fn start() -> Notices {
        let path = lite_core::paths::data_dir(APP).join("history.json");
        let history = model::History::parse(&std::fs::read_to_string(&path).unwrap_or_default());
        let ear = Ear::open(APP);
        let server = ear.is_some().then(|| Server::start(history.last_id)).flatten();
        Notices { ear, server, history, path, fresh: Vec::new() }
    }

    pub fn ear(&self) -> Option<BorrowedFd<'_>> {
        self.ear.as_ref().map(Ear::fd)
    }

    pub fn bus(&self) -> Option<BorrowedFd<'_>> {
        self.server.as_ref().map(|s| s.bus.fd())
    }

    pub fn quiet(&self) -> bool {
        self.history.dnd
    }

    /// Reads both ways in.
    pub fn take(&mut self) -> Vec<Came> {
        let now = chrono::Local::now().timestamp();
        let mut out = Vec::new();
        let said = self.ear.as_ref().map(Ear::take).unwrap_or_default();
        for m in said {
            let (verb, rest) = m.split_once(' ').unwrap_or((&m, ""));
            match verb {
                "notify" => out.extend(model::from_json(rest, now).map(|e| self.add(e))),
                "withdraw" => {
                    let (app, key) = rest.split_once(' ').unwrap_or((rest, ""));
                    let ids: Vec<u32> = self.history.entries.iter().chain(&self.fresh).filter(|e| e.app_id == app && e.key == key).map(|e| e.id).collect();
                    out.extend(ids.into_iter().map(|id| self.drop(id)));
                }
                "dnd" => {
                    self.history.dnd = match rest {
                        "on" => true,
                        "off" => false,
                        _ => !self.history.dnd,
                    };
                    self.save();
                }
                "clear" => {
                    self.history.entries.clear();
                    self.save();
                }
                _ => {}
            }
        }
        let came = match self.server.as_mut().map(Server::take) {
            Some(Ok(v)) => v,
            Some(Err(_)) => {
                self.server = None;
                Vec::new()
            }
            None => Vec::new(),
        };
        for c in came {
            match c {
                Incoming::Notify(id, n) => {
                    let mut e = model::from_bus(&n, now);
                    e.id = id;
                    out.push(self.add(e));
                }
                Incoming::Close(id) => out.push(self.drop(id)),
            }
        }
        out
    }

    fn add(&mut self, mut e: Entry) -> Came {
        e.id = self.history.add(e.clone()).0;
        if let Some(s) = &self.server {
            s.seen_id(e.id);
        }
        self.fresh.retain(|x| x.id != e.id);
        self.fresh.push(e.clone());
        self.save();
        Came::New(e)
    }

    fn drop(&mut self, id: u32) -> Came {
        self.fresh.retain(|e| e.id != id);
        self.history.remove(id);
        self.save();
        Came::Gone
    }

    /// It was looked at: its light goes out.
    pub fn seen(&mut self, id: u32) {
        self.fresh.retain(|e| e.id != id);
        if self.history.mark_read(id) {
            self.save();
        }
    }

    /// Opens what it is about, or presses its button `n`.
    pub fn press(&mut self, e: &Entry, n: Option<usize>) {
        let action = n.and_then(|n| e.buttons().nth(n).cloned());
        match (&e.source, action) {
            (Source::Lite, Some(a)) => run(&a.cmd, &e.app_id),
            (Source::Lite, None) => run(&e.open, &e.app_id),
            (_, a) => {
                let key = a.map_or_else(|| "default".to_string(), |a| a.key);
                if let Some(s) = &mut self.server {
                    s.action(e.id, &key);
                    s.closed(e.id, Closed::Dismissed);
                }
            }
        }
        self.seen(e.id);
    }

    fn save(&self) {
        if let Some(d) = self.path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Err(e) = lite_core::paths::write_atomic(&self.path, self.history.to_json().as_bytes()) {
            eprintln!("lite-thread: {}: {e}", self.path.display());
        }
    }
}

/// Only Lite's own apps are started with a command.
fn run(cmd: &str, app: &str) {
    if !cmd.is_empty() && app.starts_with("lite-") && !app.contains('/') {
        bus::send_or_start(app, cmd);
    }
}
