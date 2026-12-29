//! The windows: each one alone on a workspace of its own, two together only when one is
//! put beside the other. sway does the placing; this says where.

use std::os::fd::{AsFd, BorrowedFd};

use lite_core::sway::{self, Desk as Space, Ipc, Win, EVENT_BINDING, EVENT_WINDOW, EVENT_WORKSPACE};

/// What the desk tells the thread.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Windows came, went or changed name.
    Windows,
    /// Another window is in front.
    Front,
    /// The Super key was tapped.
    Super,
}

pub struct Desk {
    ipc: Ipc,
    pub spaces: Vec<Space>,
    /// The next new window stays with the one in front.
    pub join: bool,
    held: bool,
}

/// The number for a workspace of its own: after the one in front, or the first free one.
fn free(spaces: &[Space]) -> i32 {
    (1..).find(|n| !spaces.iter().any(|s| s.num == *n && !s.windows.is_empty())).unwrap_or(1)
}

/// The workspace where a new window finds company and should not.
fn crowded(spaces: &[Space], id: i64) -> bool {
    spaces.iter().any(|s| {
        let tiled = || s.windows.iter().filter(|w| !w.floating);
        tiled().any(|w| w.id == id) && tiled().count() > 1
    })
}

impl Desk {
    pub fn connect() -> Option<Desk> {
        let mut ipc = Ipc::connect_to(r#"["window","workspace","binding"]"#)?;
        ipc.events.set_nonblocking(true).ok()?;
        let spaces = ipc.desks();
        Some(Desk { ipc, spaces, join: false, held: false })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.ipc.events.as_fd()
    }

    /// Reads what happened. `None` when sway is gone.
    pub fn take(&mut self) -> Option<Vec<Event>> {
        let (mut new, mut out, mut keys) = (Vec::new(), Vec::new(), Vec::new());
        let alive = self.ipc.drain_each(|kind, body| match kind {
            EVENT_WINDOW => {
                if let Some((change, w)) = sway::window_event(body) {
                    if change == "new" {
                        new.push(w.id);
                    }
                    out.push(if change == "focus" { Event::Front } else { Event::Windows });
                }
            }
            EVENT_WORKSPACE => out.push(Event::Front),
            EVENT_BINDING => keys.extend(sway::binding_command(body)),
            _ => {}
        });
        for k in keys {
            match k.strip_prefix("nop lite-super ").map(str::trim) {
                Some("down") => self.held = true,
                Some("up") if std::mem::take(&mut self.held) => out.push(Event::Super),
                // Super with another key is that shortcut, not a tap.
                _ => self.held = false,
            }
        }
        if !out.is_empty() {
            self.spaces = self.ipc.desks();
            for id in new {
                if !std::mem::take(&mut self.join) && crowded(&self.spaces, id) {
                    let n = free(&self.spaces);
                    self.ipc.command(&format!("[con_id={id}] move container to workspace number {n}; workspace number {n}; [con_id={id}] focus"));
                    self.spaces = self.ipc.desks();
                }
            }
        }
        out.dedup();
        alive.then_some(out)
    }

    pub fn windows(&self) -> impl Iterator<Item = &Win> {
        self.spaces.iter().flat_map(|s| &s.windows)
    }

    /// The window in front.
    pub fn front(&self) -> Option<&Win> {
        let here = &self.spaces.iter().find(|s| s.focused)?.windows;
        here.iter().find(|w| w.focused).or(here.first())
    }

    pub fn show(&mut self, id: i64) {
        self.ipc.command(&format!("[con_id={id}] focus"));
        self.spaces = self.ipc.desks();
    }

    /// Puts window `id` at the right of the one in front. Whatever stood there goes back
    /// to a workspace of its own.
    pub fn beside(&mut self, id: i64) {
        let Some(front) = self.front().map(|w| w.id).filter(|f| *f != id) else { return };
        let Some(space) = self.spaces.iter().find(|s| s.focused).cloned() else { return };
        for w in space.windows.iter().filter(|w| !w.floating && w.id != front && w.id != id) {
            let n = free(&self.spaces);
            self.ipc.command(&format!("[con_id={}] move container to workspace number {n}", w.id));
            self.spaces = self.ipc.desks();
        }
        self.ipc.command(&format!("[con_id={front}] focus; splith; [con_id={id}] move container to workspace number {}; [con_id={id}] focus", space.num));
        self.spaces = self.ipc.desks();
    }

    pub fn close(&mut self, id: i64) {
        self.ipc.command(&format!("[con_id={id}] kill"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(id: i64, floating: bool) -> Win {
        Win { id, app_id: "a".into(), title: String::new(), rect: (0, 0, 1, 1), focused: false, visible: true, fullscreen: false, floating, handle: String::new() }
    }

    fn space(num: i32, windows: Vec<Win>) -> Space {
        Space { num, name: num.to_string(), output: "o".into(), focused: num == 1, visible: true, windows }
    }

    #[test]
    fn a_new_window_gets_its_own_place() {
        let s = [space(1, vec![win(1, false), win(2, false)]), space(3, vec![win(3, false), win(4, true)]), space(2, vec![])];
        assert!(crowded(&s, 2));
        // A dialog stays over its window.
        assert!(!crowded(&s, 4) && !crowded(&s, 3));
        assert_eq!(free(&s), 2);
    }
}
