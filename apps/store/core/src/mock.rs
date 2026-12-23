//! Test doubles of the system services the store and the polkit agent talk
//! to, served on a private bus (`dbus-daemon --session`), so nothing real is
//! ever installed, removed or refreshed while testing:
//!
//! - PackageKit 1.x: transactions with `Package`, `Details`, progress
//!   properties, `ErrorCode`, `Finished` and `Cancel`;
//! - apk-polkit-rs: calls that answer when the work is done, with
//!   `ProgressNotification` on the way;
//! - the polkit authority: `RegisterAuthenticationAgent`, and a test method
//!   that names the registered agent so a test can call it.
//!
//! The packages are a small fixed set (GIMP, Inkscape with an update, htop,
//! Lite's Notes). `slow` stretches each change over a few seconds (the
//! screenshots); `deny` makes every change fail authorization; `stall` makes
//! every change wait for the password until it is cancelled.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::backend::{apk, packagekit as pk};
use crate::bus::{Conn, Message, Ty, Value, ERROR, METHOD_CALL, METHOD_RETURN, PROPERTIES};

/// Starts a private bus; its process and address. The process ends with the
/// returned [`Child`] (kill it when done).
pub fn private_bus() -> std::io::Result<(Child, String)> {
    let mut child = Command::new("dbus-daemon").args(["--session", "--nofork", "--print-address=1"]).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let out = child.stdout.take().ok_or_else(|| std::io::Error::other("no output"))?;
    let mut line = String::new();
    BufReader::new(out).read_line(&mut line)?;
    let addr = line.trim().to_string();
    if addr.is_empty() {
        let _ = child.kill();
        return Err(std::io::Error::other("dbus-daemon gave no address"));
    }
    Ok((child, addr))
}

#[derive(Clone, Debug)]
pub struct Pkg {
    pub name: &'static str,
    pub version: &'static str,
    pub summary: &'static str,
    pub installed: bool,
    pub update: Option<&'static str>,
    pub size: u64,
}

pub fn packages() -> Vec<Pkg> {
    vec![
        Pkg { name: "gimp", version: "2.10.38-1", summary: "GNU Image Manipulation Program", installed: false, update: None, size: 21_400_000 },
        Pkg { name: "inkscape", version: "1.2.2-2", summary: "Vector graphics editor", installed: true, update: Some("1.3.2-1"), size: 18_900_000 },
        Pkg { name: "htop", version: "3.3.0-4", summary: "Interactive process viewer", installed: true, update: None, size: 160_000 },
        Pkg { name: "lite-notes", version: "0.1.3-r1", summary: "Notes: write down, find and organise markdown notes", installed: false, update: None, size: 3_100_000 },
        Pkg { name: "foot", version: "1.20.2-1", summary: "Fast Wayland terminal", installed: true, update: None, size: 300_000 },
    ]
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    /// Seconds a change takes.
    pub seconds: f32,
    /// Refuse every change as not authorized.
    pub deny: bool,
    /// Changes wait for the password and never go on (a polkit that asks
    /// nobody); only `Cancel` ends them.
    pub stall: bool,
    /// The package list is out of date: installs and updates fail to download
    /// until a forced `RefreshCache`.
    pub stale: bool,
}

/// A change running in the PackageKit double.
struct Running {
    path: String,
    started: Instant,
    names: Vec<String>,
    what: &'static str,
    last: u32,
}

fn pid_of(p: &Pkg, installed: bool) -> String {
    let v = if installed { p.version } else { p.update.unwrap_or(p.version) };
    format!("{};{};x86_64;{}", p.name, v, if installed { "installed" } else { "mock-main" })
}

/// Serves PackageKit on `addr` until `stop` is set.
pub fn serve_packagekit(addr: &str, opts: Options, stop: Arc<AtomicBool>) -> std::io::Result<()> {
    let mut c = Conn::open(addr)?;
    if !c.request_name(pk::NAME).map_err(|e| std::io::Error::other(e.to_string()))? {
        return Err(std::io::Error::other("name taken"));
    }
    let mut pkgs = packages();
    let mut n = 0;
    let mut running: Vec<Running> = Vec::new();
    let mut stalled: Vec<String> = Vec::new();
    let mut stale = opts.stale;
    let tx_sig = |c: &mut Conn, path: &str, member: &str, body: Vec<Value>| c.emit(path, pk::TX, member, body);
    while !stop.load(Ordering::Relaxed) {
        // Advance running changes.
        let mut done = Vec::new();
        for (i, r) in running.iter_mut().enumerate() {
            let total = opts.seconds.max(0.05);
            let pct = ((r.started.elapsed().as_secs_f32() / total) * 100.0).min(100.0) as u32;
            if pct != r.last {
                r.last = pct;
                let status = if pct < 50 { 8 } else { 9 };
                c.emit_changed(&r.path, pk::TX, vec![("Percentage", Value::U32(pct)), ("Status", Value::U32(status)), ("AllowCancel", Value::Bool(pct < 90))])?;
            }
            if pct >= 100 {
                done.push(i);
            }
        }
        for i in done.into_iter().rev() {
            let r = running.remove(i);
            for p in pkgs.iter_mut().filter(|p| r.names.iter().any(|n| n == p.name)) {
                match r.what {
                    "install" => p.installed = true,
                    "remove" => p.installed = false,
                    _ => {
                        if let Some(u) = p.update.take() {
                            p.version = u;
                        }
                    }
                }
                tx_sig(&mut c, &r.path, "Package", vec![Value::U32(18), Value::str(pid_of(p, true)), Value::str(p.summary)])?;
            }
            tx_sig(&mut c, &r.path, "Finished", vec![Value::U32(pk::EXIT_SUCCESS), Value::U32(1)])?;
        }
        let Some(m) = c.next(Duration::from_millis(40))? else { continue };
        if m.kind != METHOD_CALL {
            continue;
        }
        let path = m.path.clone();
        match (m.interface.as_str(), m.member.as_str()) {
            (PROPERTIES, "GetAll") => {
                let d = Value::dict(vec![("VersionMajor", Value::U32(1)), ("VersionMinor", Value::U32(3)), ("VersionMicro", Value::U32(1)), ("BackendName", Value::str("mock"))]);
                c.reply(&m, vec![d])?;
            }
            (pk::NAME, "CreateTransaction") => {
                n += 1;
                c.reply(&m, vec![Value::path(format!("/{n}_mock"))])?;
            }
            (pk::TX, "SetHints") => c.reply(&m, vec![])?,
            (pk::TX, "Cancel") => {
                c.reply(&m, vec![])?;
                let was_stalled = stalled.iter().position(|p| *p == path).map(|i| stalled.remove(i)).is_some();
                if was_stalled || running.iter().any(|r| r.path == path) {
                    running.retain(|r| r.path != path);
                    tx_sig(&mut c, &path, "ErrorCode", vec![Value::U32(pk::ERROR_TRANSACTION_CANCELLED), Value::str("Cancelled")])?;
                    tx_sig(&mut c, &path, "Finished", vec![Value::U32(pk::EXIT_CANCELLED), Value::U32(1)])?;
                }
            }
            (pk::TX, member) => {
                c.reply(&m, vec![])?;
                let arg_strs = |i: usize| -> Vec<String> { m.body.get(i).map(|v| v.items().iter().filter_map(|s| s.as_str().map(String::from)).collect()).unwrap_or_default() };
                let filter = m.body.first().and_then(Value::as_i64).unwrap_or(0) as u64;
                let names_of = |ids: &[String]| -> Vec<String> { ids.iter().map(|id| pk::split_id(id).0.to_string()).collect() };
                match member {
                    "Resolve" | "SearchNames" | "SearchDetails" | "GetPackages" | "GetUpdates" => {
                        let words = arg_strs(1);
                        for p in &pkgs {
                            let hit = match member {
                                "Resolve" => words.iter().any(|w| w == p.name),
                                "GetPackages" => filter & pk::FILTER_INSTALLED == 0 || p.installed,
                                "GetUpdates" => p.installed && p.update.is_some(),
                                _ => words.iter().all(|w| p.name.contains(w.as_str()) || p.summary.to_lowercase().contains(&w.to_lowercase())),
                            };
                            if !hit {
                                continue;
                            }
                            if member == "GetUpdates" {
                                tx_sig(&mut c, &path, "Package", vec![Value::U32(5), Value::str(pid_of(p, false)), Value::str(p.summary)])?;
                                continue;
                            }
                            if p.installed && filter & pk::FILTER_NOT_INSTALLED == 0 {
                                tx_sig(&mut c, &path, "Package", vec![Value::U32(pk::INFO_INSTALLED), Value::str(pid_of(p, true)), Value::str(p.summary)])?;
                            }
                            if (!p.installed || p.update.is_some()) && filter & pk::FILTER_INSTALLED == 0 {
                                tx_sig(&mut c, &path, "Package", vec![Value::U32(2), Value::str(pid_of(p, false)), Value::str(p.summary)])?;
                            }
                        }
                        tx_sig(&mut c, &path, "Finished", vec![Value::U32(pk::EXIT_SUCCESS), Value::U32(1)])?;
                    }
                    "GetDetails" => {
                        for id in arg_strs(0) {
                            if let Some(p) = pkgs.iter().find(|p| p.name == pk::split_id(&id).0) {
                                let d = Value::dict(vec![
                                    ("package-id", Value::str(&id)),
                                    ("summary", Value::str(p.summary)),
                                    ("description", Value::str(format!("{}.", p.summary))),
                                    ("url", Value::str(format!("https://example.org/{}", p.name))),
                                    ("license", Value::str("GPL-3.0+")),
                                    ("size", Value::U64(p.size * 3)),
                                    ("download-size", Value::U64(p.size)),
                                ]);
                                tx_sig(&mut c, &path, "Details", vec![d])?;
                            }
                        }
                        tx_sig(&mut c, &path, "Finished", vec![Value::U32(pk::EXIT_SUCCESS), Value::U32(1)])?;
                    }
                    "RefreshCache" => {
                        stale &= m.body.first().and_then(Value::as_bool) != Some(true);
                        c.emit_changed(&path, pk::TX, vec![("Status", Value::U32(7)), ("Percentage", Value::U32(50))])?;
                        tx_sig(&mut c, &path, "Finished", vec![Value::U32(pk::EXIT_SUCCESS), Value::U32(1)])?;
                    }
                    "InstallPackages" | "RemovePackages" | "UpdatePackages" => {
                        c.emit_changed(&path, pk::TX, vec![("Status", Value::U32(31)), ("Percentage", Value::U32(101))])?;
                        if opts.deny {
                            tx_sig(&mut c, &path, "ErrorCode", vec![Value::U32(pk::ERROR_NOT_AUTHORIZED), Value::str("Not authorized")])?;
                            tx_sig(&mut c, &path, "Finished", vec![Value::U32(2), Value::U32(1)])?;
                            continue;
                        }
                        if opts.stall {
                            stalled.push(path);
                            continue;
                        }
                        if stale && member != "RemovePackages" {
                            tx_sig(&mut c, &path, "ErrorCode", vec![Value::U32(pk::ERROR_PACKAGE_DOWNLOAD_FAILED), Value::str("Failed to download packages")])?;
                            tx_sig(&mut c, &path, "Finished", vec![Value::U32(2), Value::U32(1)])?;
                            continue;
                        }
                        let ids = arg_strs(1);
                        let what = match member {
                            "InstallPackages" => "install",
                            "RemovePackages" => "remove",
                            _ => "update",
                        };
                        running.push(Running { path, started: Instant::now(), names: names_of(&ids), what, last: 101 });
                    }
                    _ => {
                        tx_sig(&mut c, &path, "ErrorCode", vec![Value::U32(3), Value::str(format!("{member} is not supported by the mock"))])?;
                        tx_sig(&mut c, &path, "Finished", vec![Value::U32(2), Value::U32(1)])?;
                    }
                }
            }
            _ => c.reply_error(&m, "org.freedesktop.DBus.Error.UnknownMethod", "mock: unknown method")?,
        }
    }
    Ok(())
}

fn details_dict(p: &Pkg) -> Value {
    let state = if p.installed {
        if p.update.is_some() {
            apk::STATE_UPGRADABLE
        } else {
            apk::STATE_INSTALLED
        }
    } else {
        0
    };
    Value::dict(vec![
        ("name", Value::str(p.name)),
        ("version", Value::str(p.version)),
        ("description", Value::str(p.summary)),
        ("size", Value::U64(p.size)),
        ("installed_size", Value::U64(p.size * 3)),
        ("package_state", Value::U32(state)),
        ("staging_version", Value::str(p.update.unwrap_or(""))),
        ("url", Value::str(format!("https://example.org/{}", p.name))),
        ("license", Value::str("GPL-3.0-or-later")),
    ])
}

/// Serves apk-polkit-rs on `addr` until `stop` is set.
pub fn serve_apk(addr: &str, opts: Options, stop: Arc<AtomicBool>) -> std::io::Result<()> {
    let mut c = Conn::open(addr)?;
    if !c.request_name(apk::NAME).map_err(|e| std::io::Error::other(e.to_string()))? {
        return Err(std::io::Error::other("name taken"));
    }
    let mut pkgs = packages();
    // One change at a time, answered when done (as the real service does).
    let mut pending: Option<(Message, Instant, u32)> = None;
    while !stop.load(Ordering::Relaxed) {
        if let Some((m, started, last)) = pending.as_mut() {
            let pct = ((started.elapsed().as_secs_f32() / opts.seconds.max(0.05)) * 100.0).min(100.0) as u32;
            if pct != *last {
                *last = pct;
                c.emit(apk::PATH, apk::IFACE, "ProgressNotification", vec![Value::U32(pct)])?;
            }
            if pct >= 100 {
                let names: Vec<String> = m.body.first().map(|v| v.items().iter().filter_map(|s| s.as_str().map(String::from)).collect()).unwrap_or_default();
                for p in pkgs.iter_mut().filter(|p| names.iter().any(|n| n == p.name)) {
                    match m.member.as_str() {
                        "AddPackages" => p.installed = true,
                        "DeletePackages" => p.installed = false,
                        _ => {
                            if let Some(u) = p.update.take() {
                                p.version = u;
                            }
                        }
                    }
                }
                let m = m.clone();
                pending = None;
                c.reply(&m, vec![])?;
            }
        }
        let Some(m) = c.next(Duration::from_millis(40))? else { continue };
        if m.kind != METHOD_CALL {
            continue;
        }
        match m.member.as_str() {
            "AddPackages" | "DeletePackages" | "UpgradePackages" | "UpdateRepositories" => {
                if opts.deny {
                    c.reply_error(&m, "dev.Cogitri.apkPolkit2.Error.NotAuthorized", "Not authorized")?;
                } else if pending.is_some() {
                    c.reply_error(&m, "dev.Cogitri.apkPolkit2.Anyhow", "busy")?;
                } else {
                    pending = Some((m, Instant::now(), 101));
                }
            }
            "ListUpgradablePackages" => {
                let v: Vec<Value> = pkgs.iter().filter(|p| p.installed && p.update.is_some()).map(details_dict).collect();
                c.reply(&m, vec![Value::Array(Ty::Array(Box::new(Ty::Entry(Box::new(Ty::Str), Box::new(Ty::Var)))), v)])?;
            }
            "GetPackagesDetails" => {
                let names: Vec<String> = m.body.first().map(|v| v.items().iter().filter_map(|s| s.as_str().map(String::from)).collect()).unwrap_or_default();
                let v: Vec<Value> = names
                    .iter()
                    .map(|n| match pkgs.iter().find(|p| p.name == n) {
                        Some(p) => details_dict(p),
                        None => Value::dict(vec![("name", Value::str(n)), ("error", Value::str("not found"))]),
                    })
                    .collect();
                c.reply(&m, vec![Value::Array(Ty::Array(Box::new(Ty::Entry(Box::new(Ty::Str), Box::new(Ty::Var)))), v)])?;
            }
            _ => c.reply_error(&m, "org.freedesktop.DBus.Error.UnknownMethod", "mock: unknown method")?,
        }
    }
    Ok(())
}

pub const POLKIT: &str = "org.freedesktop.PolicyKit1";
pub const AUTHORITY_PATH: &str = "/org/freedesktop/PolicyKit1/Authority";
pub const AUTHORITY: &str = "org.freedesktop.PolicyKit1.Authority";
pub const MOCK_IFACE: &str = "org.lite.Mock";

/// Serves the polkit authority on `addr` until `stop` is set: it records the
/// agent that registers; `org.lite.Mock.Agent` names it (sender, path, subject
/// kind), and `org.lite.Mock.Begin(action, message, uids, cookie)` asks it to
/// authenticate, from the authority's own connection as polkitd does, and
/// answers when the agent does (empty, or the agent's error).
pub fn serve_polkit(addr: &str, stop: Arc<AtomicBool>) -> std::io::Result<()> {
    let mut c = Conn::open(addr)?;
    if !c.request_name(POLKIT).map_err(|e| std::io::Error::other(e.to_string()))? {
        return Err(std::io::Error::other("name taken"));
    }
    let mut agent: Option<(String, String, String)> = None;
    // BeginAuthentication serial -> the test's call waiting for the outcome.
    let mut waiting: HashMap<u32, Message> = HashMap::new();
    while !stop.load(Ordering::Relaxed) {
        let Some(m) = c.next_any(Duration::from_millis(50))? else { continue };
        if m.kind == METHOD_RETURN || m.kind == ERROR {
            if let Some(t) = waiting.remove(&m.reply_serial) {
                if m.kind == ERROR {
                    c.reply_error(&t, &m.error, "agent")?;
                } else {
                    c.reply(&t, vec![])?;
                }
            }
            continue;
        }
        if m.kind != METHOD_CALL {
            continue;
        }
        match (m.interface.as_str(), m.member.as_str()) {
            (AUTHORITY, "RegisterAuthenticationAgent") | (AUTHORITY, "RegisterAuthenticationAgentWithOptions") => {
                let kind = m.body.first().and_then(|s| s.items().first()).and_then(Value::as_str).unwrap_or("").to_string();
                let path = m.body.get(2).and_then(Value::as_str).unwrap_or("").to_string();
                if let Err(e) = check_subject(m.body.first()) {
                    c.reply_error(&m, "org.freedesktop.PolicyKit1.Error.Failed", &format!("Error getting subject: {e}"))?;
                    continue;
                }
                if agent.as_ref().is_some_and(|(s, _, _)| *s != m.sender) {
                    c.reply_error(&m, "org.freedesktop.PolicyKit1.Error.Failed", "An authentication agent already exists for the given subject")?;
                    continue;
                }
                agent = Some((m.sender.clone(), path, kind));
                c.reply(&m, vec![])?;
            }
            (AUTHORITY, "UnregisterAuthenticationAgent") => {
                agent = None;
                c.reply(&m, vec![])?;
            }
            (AUTHORITY, "AuthenticationAgentResponse2") => c.reply(&m, vec![])?,
            (MOCK_IFACE, "Agent") => match &agent {
                Some((s, p, k)) => c.reply(&m, vec![Value::str(s), Value::str(p), Value::str(k)])?,
                None => c.reply_error(&m, "org.lite.Mock.NoAgent", "no agent registered")?,
            },
            (MOCK_IFACE, "Begin") => {
                let Some((sender, path, _)) = agent.clone() else {
                    c.reply_error(&m, "org.lite.Mock.NoAgent", "no agent registered")?;
                    continue;
                };
                let s = |i: usize| m.body.get(i).and_then(Value::as_str).unwrap_or("").to_string();
                let uids: Vec<u32> = m.body.get(2).map(|v| v.items().iter().filter_map(Value::as_i64).map(|u| u as u32).collect()).unwrap_or_default();
                let ids = Value::Array(
                    Ty::Struct(vec![Ty::Str, Ty::Array(Box::new(Ty::Entry(Box::new(Ty::Str), Box::new(Ty::Var))))]),
                    uids.iter().map(|u| Value::Struct(vec![Value::str("unix-user"), Value::dict(vec![("uid", Value::U32(*u))])])).collect(),
                );
                let details = Value::Array(Ty::Entry(Box::new(Ty::Str), Box::new(Ty::Str)), vec![Value::Entry(Box::new(Value::str("program")), Box::new(Value::str("/usr/bin/lite-store")))]);
                let call = Message::call(&sender, &path, AGENT, "BeginAuthentication", vec![Value::str(s(0)), Value::str(s(1)), Value::str("package-x-generic"), details, Value::str(s(3)), ids]);
                let serial = c.send(&call)?;
                waiting.insert(serial, m);
            }
            (MOCK_IFACE, "Cancel") => {
                if let Some((sender, path, _)) = agent.clone() {
                    let cookie = m.body.first().and_then(Value::as_str).unwrap_or("").to_string();
                    c.send(&Message::call(&sender, &path, AGENT, "CancelAuthentication", vec![Value::str(cookie)]))?;
                }
                c.reply(&m, vec![])?;
            }
            _ => c.reply_error(&m, "org.freedesktop.DBus.Error.UnknownMethod", "mock: unknown method")?,
        }
    }
    Ok(())
}

/// Checks a subject `(sa{sv})` as polkitd does: each detail's variant must
/// hold exactly the type polkit expects (no variant inside the variant).
pub fn check_subject(subject: Option<&Value>) -> Result<(), String> {
    let parts = subject.map(Value::items).unwrap_or(&[]);
    let kind = parts.first().and_then(Value::as_str).ok_or("no subject kind")?;
    let raw = |k: &str| -> Option<&Value> {
        parts.get(1)?.items().iter().find_map(|e| match e {
            Value::Entry(key, v) if key.as_str() == Some(k) => match &**v {
                Value::Variant(x) => Some(&**x),
                _ => None,
            },
            _ => None,
        })
    };
    let want = |k: &str, ty: Ty| -> Result<(), String> {
        match raw(k) {
            Some(v) if v.ty() == ty => Ok(()),
            Some(v) => Err(format!("Value for key `{k}' found but is of type {:?} and type {:?} was expected", v.ty(), ty)),
            None => Err(format!("no key `{k}'")),
        }
    };
    match kind {
        "unix-session" => want("session-id", Ty::Str),
        "unix-process" => {
            want("pid", Ty::U32)?;
            want("start-time", Ty::U64)?;
            if raw("uid").is_some() { want("uid", Ty::I32) } else { Ok(()) }
        }
        k => Err(format!("unknown subject kind {k}")),
    }
}

pub const AGENT: &str = "org.freedesktop.PolicyKit1.AuthenticationAgent";

/// Asks the registered agent to authenticate, as polkitd would, and waits for
/// its answer: `Ok(())` authenticated, `Err(error name)` otherwise.
pub fn begin_auth(addr: &str, action: &str, message: &str, uids: &[u32], cookie: &str, timeout: Duration) -> Result<(), String> {
    let mut c = Conn::open(addr).map_err(|e| e.to_string())?;
    let until = Instant::now() + Duration::from_secs(10);
    while c.call(POLKIT, AUTHORITY_PATH, MOCK_IFACE, "Agent", vec![]).is_err() {
        if Instant::now() >= until {
            return Err("no agent registered".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    c.timeout = timeout;
    let uids = Value::Array(Ty::U32, uids.iter().map(|u| Value::U32(*u)).collect());
    c.call(POLKIT, AUTHORITY_PATH, MOCK_IFACE, "Begin", vec![Value::str(action), Value::str(message), uids, Value::str(cookie)]).map(|_| ()).map_err(|e| e.name)
}

/// Makes the authority withdraw request `cookie` (as when the caller gave up).
pub fn cancel_auth(addr: &str, cookie: &str) -> Result<(), String> {
    let mut c = Conn::open(addr).map_err(|e| e.to_string())?;
    c.call(POLKIT, AUTHORITY_PATH, MOCK_IFACE, "Cancel", vec![Value::str(cookie)]).map(|_| ()).map_err(|e| e.name)
}
