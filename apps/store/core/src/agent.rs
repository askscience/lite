//! Whether a polkit agent can ask the password in this session.
//!
//! polkit answers "not authorized" at once when no authentication agent is
//! registered for the session (`pkcheck`: "no agent is available"), and the
//! store used to report that as a refused password, or wait. So
//! `lite-polkit-agent` leaves a mark while it is registered:
//! `$XDG_RUNTIME_DIR/lite/polkit-agent`, holding `<pid> <subject kind>`, or
//! `other` when another agent (a different desktop's) already answers for
//! the session. Its supervisor removes the mark when the agent ends.
//!
//! The store only trusts a missing mark inside a Lite session
//! (`LITE_COMPOSITOR` is set by `lite-session`): elsewhere another desktop's
//! agent may answer without leaving one.

use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// An agent is registered (Lite's, or another one).
    Ready,
    /// A Lite session with no agent: a password cannot be asked.
    Missing,
    /// Not a Lite session, or no runtime folder: nobody can tell.
    Unknown,
}

/// The mark's path.
pub fn marker() -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty())?;
    Some(PathBuf::from(dir).join("lite").join("polkit-agent"))
}

/// Leaves the mark (`what`: `<pid> <kind>` or `other`).
pub fn mark(what: &str) {
    if let Some(p) = marker() {
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let tmp = p.with_extension("part");
        if std::fs::write(&tmp, format!("{what}\n")).is_ok() {
            let _ = std::fs::rename(&tmp, &p);
        }
    }
}

/// Removes the mark when it is `pid`'s (or any mark with `None`).
pub fn unmark(pid: Option<u32>) {
    let Some(p) = marker() else { return };
    let mine = match (pid, std::fs::read_to_string(&p)) {
        (None, _) => true,
        (Some(pid), Ok(s)) => s.split_whitespace().next() == Some(pid.to_string().as_str()),
        _ => false,
    };
    if mine {
        let _ = std::fs::remove_file(&p);
    }
}

/// Reads the mark: a live agent, another agent, or none.
pub fn state() -> State {
    let lite = std::env::var_os("LITE_COMPOSITOR").is_some_and(|v| !v.is_empty());
    let Some(p) = marker() else { return State::Unknown };
    match std::fs::read_to_string(&p) {
        Ok(s) => {
            let first = s.split_whitespace().next().unwrap_or("");
            if first == "other" {
                return State::Ready;
            }
            match first.parse::<u32>() {
                Ok(pid) if std::path::Path::new(&format!("/proc/{pid}")).exists() => State::Ready,
                _ if lite => State::Missing,
                _ => State::Unknown,
            }
        }
        Err(_) if lite => State::Missing,
        Err(_) => State::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_mark() {
        let dir = std::env::temp_dir().join(format!("lite-agent-mark-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // This test alone reads these variables in this process.
        std::env::set_var("XDG_RUNTIME_DIR", &dir);
        std::env::set_var("LITE_COMPOSITOR", "sway");
        assert_eq!(state(), State::Missing);
        mark(&format!("{} unix-session", std::process::id()));
        assert_eq!(state(), State::Ready);
        unmark(Some(1));
        assert_eq!(state(), State::Ready);
        unmark(Some(std::process::id()));
        assert_eq!(state(), State::Missing);
        mark("other");
        assert_eq!(state(), State::Ready);
        // A mark left by a dead agent.
        mark("4000000 unix-session");
        assert_eq!(state(), State::Missing);
        std::env::remove_var("LITE_COMPOSITOR");
        assert_eq!(state(), State::Unknown);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
