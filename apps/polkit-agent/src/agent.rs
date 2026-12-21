//! The resident part: registered with polkit on the system bus as the
//! session's authentication agent, it waits (no timers, no polling while
//! nothing is asked) for `BeginAuthentication`, and for each request starts
//! `lite-polkit-agent --dialog`, a window that asks the password and talks to
//! polkit's helper itself. The password never reaches this process. The
//! dialog's exit status is the answer: 0 authenticated, anything else
//! cancelled. Requests that come while a dialog is open wait their turn.
//!
//! Calls are accepted only from the bus name that owns
//! `org.freedesktop.PolicyKit1` (polkitd); when polkitd restarts the agent
//! registers again.

use std::collections::VecDeque;
use std::io::Write;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use lite_store_core::bus::{Conn, Message, Value, METHOD_CALL, SIGNAL};

use crate::users::{self, Identity};
use crate::Request;

pub const POLKIT: &str = "org.freedesktop.PolicyKit1";
const AUTHORITY_PATH: &str = "/org/freedesktop/PolicyKit1/Authority";
const AUTHORITY: &str = "org.freedesktop.PolicyKit1.Authority";
const AGENT: &str = "org.freedesktop.PolicyKit1.AuthenticationAgent";
pub const PATH: &str = "/org/lite/PolicyKit1/AuthenticationAgent";
const CANCELLED: &str = "org.freedesktop.PolicyKit1.Error.Cancelled";
const FAILED: &str = "org.freedesktop.PolicyKit1.Error.Failed";

/// A request waiting for its dialog, or shown in it.
struct Pending {
    call: Message,
    cookie: String,
    request: Request,
}

struct Shown {
    pending: Pending,
    child: Child,
}

/// The subject this agent answers for: the login session when one is known
/// (`XDG_SESSION_ID`, else logind/elogind for this process), otherwise this
/// process.
fn subject(c: &mut Conn) -> Value {
    let session = std::env::var("XDG_SESSION_ID").ok().filter(|s| !s.is_empty()).or_else(|| {
        let path = c.call("org.freedesktop.login1", "/org/freedesktop/login1", "org.freedesktop.login1.Manager", "GetSessionByPID", vec![Value::U32(std::process::id())]).ok()?;
        let path = path.first()?.as_str()?.to_string();
        c.get_prop("org.freedesktop.login1", &path, "org.freedesktop.login1.Session", "Id").ok()?.as_str().map(String::from)
    });
    match session {
        Some(id) => Value::Struct(vec![Value::str("unix-session"), Value::dict(vec![("session-id", Value::var(Value::str(id)))])]),
        None => {
            // Field 22 of /proc/self/stat: the start time, as polkit wants it.
            let start: u64 = std::fs::read_to_string("/proc/self/stat").ok().and_then(|s| s.rsplit(')').next().and_then(|r| r.split_whitespace().nth(19)).and_then(|v| v.parse().ok())).unwrap_or(0);
            // SAFETY: getuid has no preconditions.
            let uid = unsafe { libc::getuid() } as i32;
            Value::Struct(vec![
                Value::str("unix-process"),
                Value::dict(vec![("pid", Value::var(Value::U32(std::process::id()))), ("start-time", Value::var(Value::U64(start))), ("uid", Value::var(Value::I32(uid)))]),
            ])
        }
    }
}

fn locale() -> String {
    ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|v| std::env::var(v).ok().filter(|s| !s.is_empty())).unwrap_or_else(|| "C".into())
}

fn register(c: &mut Conn, subject: &Value) -> Result<(), String> {
    c.call(POLKIT, AUTHORITY_PATH, AUTHORITY, "RegisterAuthenticationAgent", vec![subject.clone(), Value::str(locale()), Value::str(PATH)]).map(|_| ()).map_err(|e| e.to_string())
}

/// The request in `call` (BeginAuthentication), with its users found.
fn request_of(call: &Message, root: &std::path::Path) -> Option<(String, Request)> {
    let b = &call.body;
    let s = |i: usize| b.get(i).and_then(Value::as_str).unwrap_or("").to_string();
    let cookie = s(4);
    if cookie.is_empty() {
        return None;
    }
    let details: Vec<(String, String)> = b.get(3).map(|d| d.entries().map(|(k, v)| (k.to_string(), v.as_str().unwrap_or("").to_string())).collect()).unwrap_or_default();
    let detail = |k: &str| details.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone()).unwrap_or_default();
    let ids: Vec<Identity> = b
        .get(5)
        .map(|v| {
            v.items()
                .iter()
                .filter_map(|id| {
                    let parts = id.items();
                    let kind = parts.first()?.as_str()?;
                    let d = parts.get(1)?;
                    match kind {
                        "unix-user" => Some(Identity::User(d.get("uid")?.inner().as_i64()? as u32)),
                        "unix-group" => Some(Identity::Group(d.get("gid")?.inner().as_i64()? as u32)),
                        _ => None,
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    // SAFETY: getuid has no preconditions.
    let me = unsafe { libc::getuid() };
    let users: Vec<crate::UserRec> = users::expand(root, &ids, me).into_iter().map(Into::into).collect();
    let program = detail("program");
    Some((cookie.clone(), Request { action: s(0), message: s(1), icon: s(2), cookie, program, users }))
}

/// Starts the dialog for `p` (this same program with `--dialog`).
fn show(p: Pending) -> Result<Shown, Box<(Pending, String)>> {
    let exe = std::env::current_exe().unwrap_or_else(|_| "lite-polkit-agent".into());
    let json = match serde_json::to_string(&p.request) {
        Ok(j) => j,
        Err(e) => return Err(Box::new((p, e.to_string()))),
    };
    // LITE_POLKIT_DIALOG: another program in its place (the tests).
    let mut cmd = match std::env::var_os("LITE_POLKIT_DIALOG").filter(|p| !p.is_empty()) {
        Some(p) => Command::new(p),
        None => {
            let mut c = Command::new(exe);
            c.arg("--dialog");
            c
        }
    };
    let child = cmd.stdin(Stdio::piped()).stdout(Stdio::null()).spawn();
    match child {
        Ok(mut child) => {
            // The request (with the cookie) goes on the dialog's stdin, never
            // on its command line.
            if let Some(mut i) = child.stdin.take() {
                let _ = i.write_all(json.as_bytes());
                let _ = i.write_all(b"\n");
            }
            Ok(Shown { pending: p, child })
        }
        Err(e) => Err(Box::new((p, e.to_string()))),
    }
}

/// Runs the agent; returns the exit status.
pub fn run() -> i32 {
    let mut c = match Conn::system() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("lite-polkit-agent: no system bus: {e}");
            return 1;
        }
    };
    c.timeout = Duration::from_secs(25);
    let _ = c.add_match(&format!("type='signal',sender='org.freedesktop.DBus',member='NameOwnerChanged',arg0='{POLKIT}'"));
    let subject = subject(&mut c);
    let kind = subject.items().first().and_then(Value::as_str).unwrap_or("").to_string();
    if !c.can_reach(POLKIT) {
        // polkit is not installed: nothing will ever ask.
        eprintln!("lite-polkit-agent: polkit is not installed");
        return 0;
    }
    let mut owner = c.name_owner(POLKIT);
    // The call starts polkit when it is not running yet (bus activation).
    match register(&mut c, &subject) {
        Ok(()) => {
            owner = c.name_owner(POLKIT);
            eprintln!("lite-polkit-agent: registered for the {kind} subject");
        }
        // Another agent already answers for this session.
        Err(e) if e.contains("already exists") => {
            eprintln!("lite-polkit-agent: not registered: {e}");
            return 0;
        }
        Err(e) if owner.is_some() => {
            eprintln!("lite-polkit-agent: not registered: {e}");
            return 1;
        }
        Err(_) => eprintln!("lite-polkit-agent: polkit is not running; waiting for it"),
    }
    let root = std::path::PathBuf::from(std::env::var("LITE_POLKIT_ROOT").unwrap_or_else(|_| "/".into()));
    let mut queue: VecDeque<Pending> = VecDeque::new();
    let mut shown: Option<Shown> = None;
    loop {
        // A dialog's end is noticed within a fifth of a second; with no dialog
        // the loop sleeps until the bus speaks.
        let wait = if shown.is_some() { Duration::from_millis(200) } else { Duration::from_secs(3600) };
        let m = match c.next(wait) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("lite-polkit-agent: system bus: {e}");
                return 1;
            }
        };
        if let Some(m) = m {
            if m.kind == SIGNAL && m.member == "NameOwnerChanged" {
                let new = m.body.get(2).and_then(Value::as_str).unwrap_or("").to_string();
                owner = (!new.is_empty()).then_some(new);
                if owner.is_some() {
                    match register(&mut c, &subject) {
                        Ok(()) => eprintln!("lite-polkit-agent: polkit restarted; registered again"),
                        Err(e) => eprintln!("lite-polkit-agent: not registered: {e}"),
                    }
                }
            } else if m.kind == METHOD_CALL && m.path == PATH && m.interface == AGENT {
                if owner.as_deref() != Some(m.sender.as_str()) {
                    let _ = c.reply_error(&m, "org.freedesktop.DBus.Error.AccessDenied", "only polkit may ask");
                    continue;
                }
                match m.member.as_str() {
                    "BeginAuthentication" => match request_of(&m, &root) {
                        Some((_, r)) if r.users.is_empty() => {
                            let _ = c.reply_error(&m, FAILED, "no user can answer this request");
                        }
                        Some((cookie, request)) => queue.push_back(Pending { call: m, cookie, request }),
                        None => {
                            let _ = c.reply_error(&m, FAILED, "malformed request");
                        }
                    },
                    "CancelAuthentication" => {
                        let cookie = m.body.first().and_then(Value::as_str).unwrap_or("").to_string();
                        if let Some(i) = queue.iter().position(|p| p.cookie == cookie) {
                            if let Some(p) = queue.remove(i) {
                                let _ = c.reply_error(&p.call, CANCELLED, "cancelled");
                            }
                        }
                        if shown.as_ref().is_some_and(|s| s.pending.cookie == cookie) {
                            if let Some(mut s) = shown.take() {
                                let _ = s.child.kill();
                                let _ = s.child.wait();
                                let _ = c.reply_error(&s.pending.call, CANCELLED, "cancelled");
                            }
                        }
                        let _ = c.reply(&m, vec![]);
                    }
                    _ => {
                        let _ = c.reply_error(&m, "org.freedesktop.DBus.Error.UnknownMethod", "unknown method");
                    }
                }
            } else if m.kind == METHOD_CALL {
                let _ = c.reply_error(&m, "org.freedesktop.DBus.Error.UnknownObject", "no such object");
            }
        }
        // The dialog ended: its status is the answer.
        if let Some(s) = shown.as_mut() {
            if let Ok(Some(status)) = s.child.try_wait() {
                let s = shown.take().expect("shown");
                if status.success() {
                    let _ = c.reply(&s.pending.call, vec![]);
                } else {
                    let _ = c.reply_error(&s.pending.call, CANCELLED, "dismissed");
                }
            }
        }
        if shown.is_none() {
            if let Some(p) = queue.pop_front() {
                match show(p) {
                    Ok(s) => shown = Some(s),
                    Err(err) => {
                        let (p, e) = *err;
                        eprintln!("lite-polkit-agent: cannot show the dialog: {e}");
                        let _ = c.reply_error(&p.call, FAILED, "the dialog could not start");
                    }
                }
            }
        }
    }
}
