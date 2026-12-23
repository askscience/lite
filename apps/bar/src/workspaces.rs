//! The workspace bar (LiteAura's `#workspace-bar`): sway's workspaces as
//! numbered pills, the focused one in the accent; a click switches to it.
//!
//! The list is read again on sway's workspace events only (a connection
//! subscribed to `["workspace"]`). `lite-bar workspace next|prev`, run by the
//! touchpad gestures and keys, steps as LiteAura does: past the last workspace
//! it opens a new one when the current holds windows, else wraps to the first.

use std::os::fd::{AsFd, BorrowedFd};

use lite_core::sway::{self, quote, Ipc, Workspace};
use lite_core::theme::c;
use lite_ui::canvas::{fill_ring, fill_rrect};
use lite_ui::{color, widgets, Canvas, Text, Weight, R};

/// LiteAura's cap on workspaces.
pub const MAX: i32 = 9;
const H: f32 = 22.0;
const MIN_W: f32 = 22.0;
const GAP: f32 = 4.0;

pub struct Workspaces {
    ipc: Option<Ipc>,
    pub list: Vec<Workspace>,
}

impl Workspaces {
    pub fn new() -> Workspaces {
        let mut ipc = Ipc::connect_to(r#"["workspace"]"#);
        let list = ipc.as_mut().map(|i| i.workspaces()).unwrap_or_default();
        Workspaces { ipc, list }
    }

    pub fn fd(&self) -> Option<BorrowedFd<'_>> {
        self.ipc.as_ref().map(|i| i.events.as_fd())
    }

    /// Reads sway's events; true when the list changed.
    pub fn events(&mut self) -> bool {
        let Some(ipc) = self.ipc.as_mut() else { return false };
        let mut any = false;
        if !ipc.drain_each(|_, _| any = true) {
            self.ipc = None;
            return false;
        }
        if !any {
            return false;
        }
        let list = ipc.workspaces();
        if list == self.list {
            return false;
        }
        self.list = list;
        true
    }

    pub fn switch(&mut self, name: &str) {
        if let Some(ipc) = self.ipc.as_mut() {
            ipc.command(&format!("workspace {}", quote(name)));
        }
    }

    fn label(w: &Workspace) -> String {
        if w.num >= 0 {
            w.num.to_string()
        } else {
            w.name.chars().take(3).collect()
        }
    }

    /// The width of the pills.
    pub fn width(&self, text: &Text) -> f32 {
        if self.list.len() < 2 {
            return 0.0;
        }
        self.list.iter().map(|w| pill_w(text, &Self::label(w)) + GAP).sum::<f32>() - GAP
    }

    /// Paints the pills from `x`; returns each one's rectangle and its workspace.
    /// One workspace alone shows nothing (as the dots of a single page).
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, x: f32, hover: &dyn Fn(usize) -> f32) -> Vec<(R, String)> {
        let mut out = Vec::new();
        if self.list.len() < 2 {
            return out;
        }
        let (accent, muted, fg) = (c("palette.accent"), c("bar.date"), c("bar.text"));
        let mut x = x;
        let y = (lite_core::theme::BAR_H as f32 - H) / 2.0;
        for (i, w) in self.list.iter().enumerate() {
            let label = Self::label(w);
            let pw = pill_w(text, &label);
            let r = (x, y, pw, H);
            let rad = H / 2.0;
            if w.focused {
                fill_rrect(cv, r.0, r.1, r.2, r.3, rad, color::fade(accent, 0.18));
                fill_ring(cv, (r.0, r.1, r.2, r.3, rad), (r.0 + 1.0, r.1 + 1.0, r.2 - 2.0, r.3 - 2.0, rad - 1.0), accent);
            } else {
                widgets::highlight(cv, r, rad, lite_core::theme::n("bar.hover"), hover(i));
            }
            let ink = if w.focused {
                accent
            } else if w.urgent {
                c("control.warn")
            } else if hover(i) > 0.5 {
                fg
            } else {
                muted
            };
            text.draw_center(cv, &label, r.0 + r.2 / 2.0, r.1 + 15.5, 12.0, Weight::Medium, ink);
            out.push((r, w.name.clone()));
            x += pw + GAP;
        }
        out
    }
}

fn pill_w(text: &Text, label: &str) -> f32 {
    (text.width(label, 12.0, Weight::Medium) + 14.0).max(MIN_W).round()
}

/// Where a step goes from the focused workspace, as LiteAura's `stepWorkspace`:
/// the next one; past the last a new one when this one holds windows (up to
/// [`MAX`]), else the first; before the first, the last. `None`: stay.
pub fn step(list: &[Workspace], next: bool) -> Option<String> {
    let nums: Vec<&Workspace> = list.iter().filter(|w| w.num >= 0).collect();
    let i = nums.iter().position(|w| w.focused)?;
    let cur = nums[i];
    let to = if next {
        match nums.get(i + 1) {
            Some(w) => w.name.clone(),
            None if cur.windows && cur.num < MAX => {
                // The first free number after the last.
                (cur.num + 1).to_string()
            }
            None => nums[0].name.clone(),
        }
    } else if i > 0 {
        nums[i - 1].name.clone()
    } else {
        nums[nums.len() - 1].name.clone()
    };
    (to != cur.name).then_some(to)
}

/// The lowest free workspace number (LiteAura's New workspace), up to [`MAX`].
pub fn free(list: &[Workspace]) -> Option<String> {
    (1..=MAX).find(|n| !list.iter().any(|w| w.num == *n)).map(|n| n.to_string())
}

/// Where the windows of the focused workspace go when it is removed, as LiteAura's
/// `removeWorkspace`: the one before, else the one after. `None`: it is the last one.
pub fn neighbour(list: &[Workspace]) -> Option<String> {
    let i = list.iter().position(|w| w.focused)?;
    let to = if i > 0 { list.get(i - 1) } else { list.get(i + 1) };
    to.map(|w| w.name.clone())
}

/// Moves the focused workspace's windows next door and goes there: sway drops a
/// workspace that is empty and out of sight.
fn remove(list: &[Workspace]) -> i32 {
    let (Some(to), Some(mut ipc)) = (neighbour(list), Ipc::connect_to("[]")) else { return 1 };
    let to = quote(&to);
    let mut all: Vec<String> = ipc.desks().iter().filter(|d| d.focused).flat_map(|d| &d.windows).map(|w| format!("[con_id={}] move container to workspace {to}", w.id)).collect();
    all.push(format!("workspace {to}"));
    i32::from(!sway::run_once(&all.join("; ")))
}

/// `lite-bar workspace next|prev|new|remove`: one step, straight through sway (the
/// bar need not run). Returns the exit status.
pub fn command(dir: &str) -> i32 {
    let list = sway::workspaces_now();
    let to = match dir {
        "next" => step(&list, true),
        "prev" => step(&list, false),
        "new" => free(&list),
        "remove" => return remove(&list),
        _ => {
            eprintln!("usage: lite-bar workspace next|prev|new|remove");
            return 2;
        }
    };
    match to {
        Some(to) => {
            if sway::run_once(&format!("workspace {}", quote(&to))) {
                0
            } else {
                1
            }
        }
        None => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws(list: &[(i32, bool, bool)]) -> Vec<Workspace> {
        list.iter()
            .map(|&(num, focused, windows)| Workspace { num, name: num.to_string(), focused, visible: focused, urgent: false, windows })
            .collect()
    }

    #[test]
    fn steps_like_liteaura() {
        // In the middle: the neighbours.
        assert_eq!(step(&ws(&[(1, false, true), (2, true, true), (3, false, true)]), true).as_deref(), Some("3"));
        assert_eq!(step(&ws(&[(1, false, true), (2, true, true), (3, false, true)]), false).as_deref(), Some("1"));
        // Past the last with windows: a new one.
        assert_eq!(step(&ws(&[(1, false, true), (2, true, true)]), true).as_deref(), Some("3"));
        // Past the last, empty: back to the first.
        assert_eq!(step(&ws(&[(1, false, true), (2, true, false)]), true).as_deref(), Some("1"));
        // Before the first: the last.
        assert_eq!(step(&ws(&[(1, true, true), (4, false, true)]), false).as_deref(), Some("4"));
        // Alone and empty: stay.
        assert_eq!(step(&ws(&[(1, true, false)]), true), None);
        assert_eq!(step(&ws(&[(1, true, false)]), false), None);
        // At the cap: wrap.
        assert_eq!(step(&ws(&[(1, false, true), (9, true, true)]), true).as_deref(), Some("1"));
    }

    #[test]
    fn a_removed_workspace_joins_its_neighbour() {
        assert_eq!(neighbour(&ws(&[(1, false, true), (2, true, true), (3, false, true)])).as_deref(), Some("1"));
        assert_eq!(neighbour(&ws(&[(2, true, true), (5, false, true)])).as_deref(), Some("5"));
        assert_eq!(neighbour(&ws(&[(1, true, true)])), None);
    }

    #[test]
    fn finds_a_free_number() {
        assert_eq!(free(&ws(&[(1, true, true), (2, false, true), (4, false, true)])).as_deref(), Some("3"));
        let full: Vec<(i32, bool, bool)> = (1..=9).map(|n| (n, n == 1, true)).collect();
        assert_eq!(free(&ws(&full)), None);
    }

    #[test]
    fn quotes_names() {
        assert_eq!(quote(r#"a "b""#), r#""a \"b\"""#);
    }
}
