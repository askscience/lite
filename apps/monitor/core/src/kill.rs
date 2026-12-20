//! Ending a process: the guard, the signal, and the confirmations the
//! assistant's requests wait on.
//!
//! The assistant never ends a process by itself. `monitor_kill` checks the
//! target and parks a request under a one-time token; the desktop asks the
//! user (`web/hud.js`), and only the user's "yes" posts the token back to
//! `POST /api/monitor/kill`, which checks everything again and signals.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::guard;
use crate::procs;

pub const CONFIRM_TTL: Duration = Duration::from_secs(180);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Sig {
    /// SIGTERM: ask the program to quit (it may save its work).
    Term,
    /// SIGKILL: stop it at once.
    Kill,
}

impl Sig {
    pub fn parse(s: Option<&str>) -> Option<Sig> {
        match s.unwrap_or("term").to_ascii_lowercase().as_str() {
            "term" | "end" | "sigterm" | "quit" => Some(Sig::Term),
            "kill" | "force" | "sigkill" => Some(Sig::Kill),
            _ => None,
        }
    }
    fn raw(self) -> i32 {
        match self {
            Sig::Term => libc::SIGTERM,
            Sig::Kill => libc::SIGKILL,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Sig::Term => "term",
            Sig::Kill => "kill",
        }
    }
}

/// A live process the guard has looked at.
#[derive(Debug, Clone, Serialize)]
pub struct Checked {
    pub pid: i32,
    pub start: u64,
    pub name: String,
    pub cmd: String,
    pub user: String,
    pub mem: u64,
}

/// Read the process now and run the guard. `start`, when given, must match
/// (the pid has not been reused since the caller saw it).
pub fn inspect(pid: i32, start: Option<u64>, caller_uid: Option<u32>) -> Result<Checked, &'static str> {
    let st = procs::read_stat(pid).ok_or("gone")?;
    if let Some(s) = start {
        if s != st.start {
            return Err("gone");
        }
    }
    let uid = procs::read_uid(pid).ok_or("gone")?;
    let cmd = procs::read_cmdline(pid);
    let name = procs::display_name(&st.comm, &cmd);
    let target = guard::Target { pid, ppid: st.ppid, name: name.clone(), cmd: cmd.clone(), exe: procs::read_exe(pid), uid };
    guard::check(&target, &guard::live_ctx(caller_uid))?;
    Ok(Checked { pid, start: st.start, name, cmd, user: procs::user_name(uid), mem: st.rss_pages * procs::page_size() })
}

/// Inspect, then signal.
pub fn signal(pid: i32, start: Option<u64>, sig: Sig, caller_uid: Option<u32>) -> Result<Checked, &'static str> {
    let c = inspect(pid, start, caller_uid)?;
    // SAFETY: kill(2) with a checked positive pid and a valid signal.
    let rc = unsafe { libc::kill(pid, sig.raw()) };
    if rc != 0 {
        let errno = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
        return Err(if errno == libc::ESRCH { "gone" } else { "denied" });
    }
    Ok(c)
}

/* ── Confirmations ───────────────────────────────────────────── */

#[derive(Debug, Clone)]
pub struct Pending {
    pub user_id: String,
    pub pid: i32,
    pub start: u64,
    pub sig: Sig,
    pub created: Instant,
}

fn pending() -> &'static Mutex<HashMap<String, Pending>> {
    static P: OnceLock<Mutex<HashMap<String, Pending>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn park(user_id: &str, pid: i32, start: u64, sig: Sig) -> String {
    let token = uuid::Uuid::new_v4().to_string();
    let mut map = pending().lock().unwrap_or_else(|e| e.into_inner());
    map.retain(|_, p| p.created.elapsed() < CONFIRM_TTL);
    map.insert(token.clone(), Pending { user_id: user_id.to_string(), pid, start, sig, created: Instant::now() });
    token
}

/// Take a parked request (one use). Expired or someone else's: `None`.
pub fn take(token: &str, user_id: &str) -> Option<Pending> {
    let mut map = pending().lock().unwrap_or_else(|e| e.into_inner());
    let p = map.remove(token)?;
    (p.user_id == user_id && p.created.elapsed() < CONFIRM_TTL).then_some(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_single_use_and_per_user() {
        let t = park("u1", 4242, 7, Sig::Term);
        assert!(take(&t, "u2").is_none());
        // a wrong user consumed it: gone for good
        assert!(take(&t, "u1").is_none());
        let t = park("u1", 4242, 7, Sig::Kill);
        let p = take(&t, "u1").unwrap();
        assert_eq!((p.pid, p.start, p.sig), (4242, 7, Sig::Kill));
        assert!(take(&t, "u1").is_none());
    }

    #[test]
    fn signals_parse() {
        assert_eq!(Sig::parse(None), Some(Sig::Term));
        assert_eq!(Sig::parse(Some("force")), Some(Sig::Kill));
        assert_eq!(Sig::parse(Some("hup")), None);
    }

    #[test]
    fn guard_refuses_pid1_and_self_and_ends_a_child() {
        assert_eq!(inspect(1, None, None).err(), Some("system"));
        assert_eq!(inspect(std::process::id() as i32, None, None).err(), Some("liteaura"));
        if unsafe { libc::geteuid() } == 0 {
            return; // as root every process is "root": the guard refuses them all
        }
        // A child of ours: still an ordinary process of our own user.
        let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let pid = child.id() as i32;
        let st = procs::read_stat(pid).unwrap();
        assert_eq!(inspect(pid, Some(st.start + 1), None).err(), Some("gone"));
        let c = signal(pid, Some(st.start), Sig::Term, None).unwrap();
        assert_eq!(c.name, "sleep");
        let status = child.wait().unwrap();
        assert!(!status.success());
        // Another user's uid as the caller: refused.
        let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let other = unsafe { libc::geteuid() } + 1;
        assert_eq!(inspect(child.id() as i32, None, Some(other)).err(), Some("other_user"));
        let _ = child.kill();
        let _ = child.wait();
    }
}
