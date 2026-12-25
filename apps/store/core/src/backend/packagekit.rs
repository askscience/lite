//! PackageKit 1.x over D-Bus: one transaction per operation.
//!
//! A transaction is made with `CreateTransaction`, given hints (language,
//! interactive), started with one method (`Resolve`, `InstallPackages`, ...)
//! and then reports through signals on its own object path: `Package`
//! (or `Packages` in batches), `Details`, `ErrorCode`, `Finished`, and
//! `PropertiesChanged` for `Percentage`, `Status` and `AllowCancel`.
//! Authorization happens inside the transaction (status `WAITING_FOR_AUTH`):
//! PackageKit asks polkit, polkit asks the session's agent.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::{Backend, Kind, OnProgress, OpError, OpResult, Package, Progress, Stage, Update, AUTH_MAX};
use crate::agent;
use crate::bus::{strings, Conn, Value, PROPERTIES, SIGNAL};

pub const NAME: &str = "org.freedesktop.PackageKit";
pub const PATH: &str = "/org/freedesktop/PackageKit";
pub const TX: &str = "org.freedesktop.PackageKit.Transaction";

// Filters (bit positions of PkFilterEnum).
pub const FILTER_NONE: u64 = 1 << 1;
pub const FILTER_INSTALLED: u64 = 1 << 2;
pub const FILTER_NOT_INSTALLED: u64 = 1 << 3;
pub const FILTER_NOT_DEVELOPMENT: u64 = 1 << 5;
pub const FILTER_NEWEST: u64 = 1 << 16;
pub const FILTER_ARCH: u64 = 1 << 18;
pub const FILTER_NOT_SOURCE: u64 = 1 << 21;
/// Transaction flag: only signed packages from trusted repositories.
pub const ONLY_TRUSTED: u64 = 1 << 1;

pub const INFO_INSTALLED: u32 = 1;
/// Held back (a pin, a hold, a conflict): listed by `GetUpdates`, not installable.
pub const INFO_BLOCKED: u32 = 9;

/// The low half of a package's info is what it is; newer PackageKit adds the severity above it.
fn blocked(info: u32) -> bool {
    info & 0xffff == INFO_BLOCKED
}
pub const EXIT_SUCCESS: u32 = 1;
pub const EXIT_CANCELLED: u32 = 3;
pub const EXIT_CANCELLED_PRIORITY: u32 = 9;
pub const ERROR_PACKAGE_NOT_FOUND: u32 = 8;
pub const ERROR_PACKAGE_DOWNLOAD_FAILED: u32 = 10;
pub const ERROR_TRANSACTION_CANCELLED: u32 = 17;
pub const ERROR_NOT_AUTHORIZED: u32 = 48;

/// What a finished transaction reported.
#[derive(Default, Debug)]
pub struct Outcome {
    /// (info, package id, summary)
    pub packages: Vec<(u32, String, String)>,
    pub details: Vec<Value>,
}

/// The parts of a package id `name;version;arch;data`.
pub fn split_id(id: &str) -> (&str, &str, &str, &str) {
    let mut it = id.splitn(4, ';');
    (it.next().unwrap_or(""), it.next().unwrap_or(""), it.next().unwrap_or(""), it.next().unwrap_or(""))
}

pub fn stage_of(status: u32) -> Stage {
    match status {
        1 | 2 | 30 => Stage::Waiting,
        31 => Stage::Authorizing,
        4 | 5 | 13 | 27 | 29 => Stage::Resolving,
        8 | 20..=25 => Stage::Downloading,
        9 | 14 | 15 | 16 | 35 | 36 => Stage::Installing,
        6 | 12 => Stage::Removing,
        10 => Stage::Updating,
        7 => Stage::Refreshing,
        11 | 18 | 28 | 32..=34 => Stage::Finishing,
        _ => Stage::Starting,
    }
}

pub struct PackageKit {
    c: Conn,
    backend: String,
    version: String,
    locale: String,
}

impl PackageKit {
    pub fn new(mut c: Conn) -> Result<PackageKit, String> {
        // The service may be started by the bus on the first call.
        let props = c.get_all(NAME, PATH, NAME).map_err(|e| e.to_string())?;
        let num = |k: &str| props.get(k).and_then(Value::as_i64).unwrap_or(0);
        let version = format!("{}.{}.{}", num("VersionMajor"), num("VersionMinor"), num("VersionMicro"));
        let backend = props.get("BackendName").and_then(Value::as_str).unwrap_or("").to_string();
        let locale = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|v| std::env::var(v).ok().filter(|s| !s.is_empty())).unwrap_or_else(|| "C".into());
        c.timeout = Duration::from_secs(60);
        Ok(PackageKit { c, backend, version, locale })
    }

    /// Runs `op`; when a package of the list is no longer in its repository,
    /// fetches the list again and runs `op` once more. The first error stands
    /// when the list cannot be fetched (no network).
    fn fresh(&mut self, progress: OnProgress, mut op: impl FnMut(&mut Self, OnProgress) -> OpResult<()>) -> OpResult<()> {
        let first = match op(self, &mut *progress) {
            Err(e) if e.code == super::STALE_LIST => e,
            r => return r,
        };
        match self.run("RefreshCache", vec![Value::Bool(true)], Some(&mut *progress)) {
            Ok(_) => op(self, progress),
            Err(e) if e.cancelled => Err(e),
            Err(_) => Err(first),
        }
    }

    /// Runs one transaction method to its end.
    pub fn run(&mut self, method: &str, args: Vec<Value>, mut progress: Option<OnProgress>) -> OpResult<Outcome> {
        let err = |e: crate::bus::Error| OpError::new(e.to_string());
        let r = self.c.call(NAME, PATH, NAME, "CreateTransaction", vec![]).map_err(err)?;
        let path = r.first().and_then(Value::as_str).ok_or_else(|| OpError::new("PackageKit: no transaction"))?.to_string();
        let hints = vec![format!("locale={}", self.locale), "interactive=true".into(), "background=false".into(), "supports-plural-signals=true".into()];
        let _ = self.c.call(NAME, &path, TX, "SetHints", vec![strings(&hints)]);
        let rule = format!("type='signal',sender='{NAME}',path='{path}'");
        self.c.add_match(&rule).map_err(err)?;
        let out = self.wait(&path, method, args, &mut progress);
        let _ = self.c.remove_match(&rule);
        out
    }

    fn wait(&mut self, path: &str, method: &str, args: Vec<Value>, progress: &mut Option<OnProgress>) -> OpResult<Outcome> {
        if let Err(e) = self.c.call(NAME, path, TX, method, args) {
            let denied = e.name.ends_with("RefusedByPolicy") || e.name.ends_with("NotAuthorized") || e.name.contains("AccessDenied");
            if denied {
                return Err(OpError::refused(e.to_string(), e.message.to_lowercase().contains("dismiss")));
            }
            return Err(OpError::new(e.to_string()));
        }
        let mut out = Outcome::default();
        let mut state = Progress { can_cancel: true, ..Default::default() };
        let mut error: Option<(u32, String)> = None;
        let mut cancel_sent: Option<Instant> = None;
        let mut quiet = Instant::now();
        // Since when the transaction waits for the password.
        let mut auth_since: Option<Instant> = None;
        let no_agent_wait = super::no_agent_wait();
        loop {
            let m = self.c.next(Duration::from_secs(1)).map_err(|e| OpError::new(e.to_string()))?;
            // Once a second while nothing comes, and after each signal: the
            // password wait and the user's cancel are looked at even when
            // PackageKit says nothing (it is silent while polkit asks).
            if let Some(since) = auth_since {
                let waited = since.elapsed();
                let missing = waited >= no_agent_wait && agent::state() == agent::State::Missing;
                if missing || waited >= AUTH_MAX {
                    let _ = self.c.call(NAME, path, TX, "Cancel", vec![]);
                    return Err(if missing { OpError::no_agent() } else { OpError::auth_timeout() });
                }
            }
            if let Some(t) = cancel_sent {
                // PackageKit did not end the transaction: the user asked, the
                // store stops waiting.
                if t.elapsed() > Duration::from_secs(5) {
                    return Err(OpError::cancelled());
                }
            } else if let Some(cb) = progress.as_mut() {
                if m.is_none() && !cb(&state) && state.can_cancel {
                    cancel_sent = Some(Instant::now());
                    let _ = self.c.call(NAME, path, TX, "Cancel", vec![]);
                }
            }
            let Some(m) = m else {
                if quiet.elapsed() > Duration::from_secs(30) {
                    if !self.c.has_owner(NAME) {
                        return Err(OpError::new("PackageKit stopped"));
                    }
                    quiet = Instant::now();
                }
                continue;
            };
            if m.kind != SIGNAL || m.path != path {
                continue;
            }
            quiet = Instant::now();
            let b = &m.body;
            let s = |i: usize| b.get(i).and_then(Value::as_str).unwrap_or("").to_string();
            let u = |i: usize| b.get(i).and_then(Value::as_i64).unwrap_or(0) as u32;
            let mut changed = false;
            match (m.interface.as_str(), m.member.as_str()) {
                (TX, "Package") => {
                    out.packages.push((u(0), s(1), s(2)));
                    if u(0) >= 10 && u(0) <= 22 {
                        state.item = split_id(&s(1)).0.to_string();
                        changed = true;
                    }
                }
                (TX, "Packages") => {
                    for p in b.first().map(Value::items).unwrap_or(&[]) {
                        let f = p.items();
                        let g = |i: usize| f.get(i).and_then(Value::as_str).unwrap_or("").to_string();
                        out.packages.push((f.first().and_then(Value::as_i64).unwrap_or(0) as u32, g(1), g(2)));
                    }
                }
                (TX, "Details") => out.details.extend(b.first().cloned()),
                (TX, "ErrorCode") => error = Some((u(0), s(1))),
                (TX, "Finished") => {
                    let exit = u(0);
                    if exit == EXIT_SUCCESS {
                        return Ok(out);
                    }
                    let not_authorized = matches!(error, Some((ERROR_NOT_AUTHORIZED, _)));
                    let cancelled = exit == EXIT_CANCELLED || exit == EXIT_CANCELLED_PRIORITY || not_authorized || matches!(error, Some((ERROR_TRANSACTION_CANCELLED, _)));
                    let error_code = error.as_ref().map(|e| e.0);
                    let message = error.map(|(_, d)| d).filter(|d| !d.is_empty()).unwrap_or_else(|| format!("{method} failed"));
                    if not_authorized && cancel_sent.is_none() {
                        // Refused without an agent: no prompt was ever shown.
                        return Err(OpError::refused(message, true));
                    }
                    // The package list may be older than the repository, which
                    // keeps only the current packages.
                    let gone = matches!(error_code, Some(ERROR_PACKAGE_NOT_FOUND | ERROR_PACKAGE_DOWNLOAD_FAILED));
                    return Err(OpError { message, cancelled, code: if gone { super::STALE_LIST } else { "" } });
                }
                (TX, "Destroy") => return Err(OpError::new(format!("{method}: the transaction ended"))),
                (PROPERTIES, "PropertiesChanged") => {
                    let props = b.get(1).cloned().unwrap_or(Value::Struct(vec![]));
                    if let Some(p) = props.get("Percentage").and_then(Value::as_i64) {
                        state.percent = (p <= 100).then_some(p as u8);
                        changed = true;
                    }
                    if let Some(st) = props.get("Status").and_then(Value::as_i64) {
                        state.stage = stage_of(st as u32);
                        changed = true;
                    }
                    if let Some(c) = props.get("AllowCancel").and_then(Value::as_bool) {
                        state.can_cancel = c;
                        changed = true;
                    }
                    if state.stage == Stage::Authorizing {
                        // Nothing has changed yet: the wait for the password
                        // can always be left.
                        state.can_cancel = true;
                        auth_since.get_or_insert_with(Instant::now);
                    } else {
                        auth_since = None;
                    }
                    if let Some(id) = props.get("LastPackage").and_then(Value::as_str) {
                        let n = split_id(id).0;
                        if !n.is_empty() {
                            state.item = n.to_string();
                            changed = true;
                        }
                    }
                }
                _ => {}
            }
            if changed {
                if let Some(cb) = progress.as_mut() {
                    if !cb(&state) && cancel_sent.is_none() && state.can_cancel {
                        cancel_sent = Some(Instant::now());
                        let _ = self.c.call(NAME, path, TX, "Cancel", vec![]);
                    }
                }
            }
        }
    }

    /// The package ids of `names`, preferring the newest available one (or
    /// the installed one with `installed`).
    fn resolve(&mut self, names: &[String], filter: u64) -> OpResult<Vec<String>> {
        let out = self.run("Resolve", vec![Value::U64(filter), strings(names)], None)?;
        let mut ids: Vec<String> = Vec::new();
        for n in names {
            let best = out.packages.iter().filter(|(_, id, _)| split_id(id).0 == n).max_by(|a, b| crate::appstream::version_cmp(split_id(&a.1).1, split_id(&b.1).1));
            match best {
                Some((_, id, _)) => ids.push(id.clone()),
                None => return Err(OpError::new(format!("{n}: no such package"))),
            }
        }
        Ok(ids)
    }
}

impl Backend for PackageKit {
    fn kind(&self) -> Kind {
        Kind::PackageKit
    }

    fn describe(&mut self) -> String {
        if self.backend.is_empty() {
            format!("PackageKit {}", self.version)
        } else {
            format!("PackageKit {} · {}", self.version, self.backend)
        }
    }

    fn installed(&mut self) -> OpResult<HashMap<String, String>> {
        let out = self.run("GetPackages", vec![Value::U64(FILTER_INSTALLED)], None)?;
        let mut map = HashMap::new();
        for (_, id, _) in out.packages {
            let (n, v, _, _) = split_id(&id);
            map.insert(n.to_string(), v.to_string());
        }
        Ok(map)
    }

    fn updates(&mut self) -> OpResult<Vec<Update>> {
        let out = self.run("GetUpdates", vec![Value::U64(FILTER_NONE)], None)?;
        let installed = self.installed().unwrap_or_default();
        let mut v: Vec<Update> = out
            .packages
            .iter()
            .filter(|(info, _, _)| !blocked(*info))
            .map(|(_, id, _)| {
                let (n, ver, _, _) = split_id(id);
                Update { name: n.to_string(), from: installed.get(n).cloned().unwrap_or_default(), to: ver.to_string(), size: 0 }
            })
            .collect();
        v.sort_by(|a, b| a.name.cmp(&b.name));
        v.dedup_by(|a, b| a.name == b.name);
        Ok(v)
    }

    fn search(&mut self, terms: &str) -> OpResult<Vec<Package>> {
        let words: Vec<String> = terms.split_whitespace().map(String::from).collect();
        if words.is_empty() {
            return Ok(Vec::new());
        }
        let filter = FILTER_NEWEST | FILTER_NOT_DEVELOPMENT | FILTER_NOT_SOURCE | FILTER_ARCH;
        let out = self.run("SearchDetails", vec![Value::U64(filter), strings(&words)], None)?;
        let mut seen = std::collections::HashSet::new();
        Ok(out
            .packages
            .into_iter()
            .filter_map(|(info, id, summary)| {
                let (n, v, _, data) = split_id(&id);
                seen.insert(n.to_string()).then(|| Package {
                    name: n.to_string(),
                    version: v.to_string(),
                    summary,
                    installed: info == INFO_INSTALLED || data.starts_with("installed"),
                    ..Default::default()
                })
            })
            .take(200)
            .collect())
    }

    fn details(&mut self, names: &[String]) -> OpResult<Vec<Package>> {
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let out = self.run("Resolve", vec![Value::U64(FILTER_NEWEST), strings(names)], None)?;
        let ids: Vec<String> = out.packages.iter().map(|p| p.1.clone()).collect();
        let installed: HashMap<String, bool> = out.packages.iter().map(|(info, id, _)| (split_id(id).0.to_string(), *info == INFO_INSTALLED || split_id(id).3.starts_with("installed"))).collect();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let d = self.run("GetDetails", vec![strings(&ids)], None)?;
        Ok(d.details
            .iter()
            .map(|v| {
                let id = v.get("package-id").or_else(|| v.get("package_id")).and_then(Value::as_str).unwrap_or("");
                let (n, ver, _, _) = split_id(id);
                let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                Package {
                    name: n.to_string(),
                    version: ver.to_string(),
                    summary: s("summary"),
                    description: s("description").or_if_empty(s("detail")),
                    url: s("url"),
                    license: s("license"),
                    size: v.get("download-size").and_then(Value::as_i64).unwrap_or(0).max(0) as u64,
                    installed_size: v.get("size").and_then(Value::as_i64).unwrap_or(0).max(0) as u64,
                    installed: installed.get(n).copied().unwrap_or(false),
                }
            })
            .collect())
    }

    fn install(&mut self, names: &[String], progress: OnProgress) -> OpResult<()> {
        self.fresh(progress, |pk, progress| {
            progress(&Progress { stage: Stage::Resolving, can_cancel: false, ..Default::default() });
            let ids = pk.resolve(names, FILTER_NOT_INSTALLED | FILTER_NEWEST | FILTER_ARCH)?;
            pk.run("InstallPackages", vec![Value::U64(ONLY_TRUSTED), strings(&ids)], Some(progress)).map(|_| ())
        })
    }

    fn remove(&mut self, names: &[String], progress: OnProgress) -> OpResult<()> {
        progress(&Progress { stage: Stage::Resolving, can_cancel: false, ..Default::default() });
        let ids = self.resolve(names, FILTER_INSTALLED)?;
        self.run("RemovePackages", vec![Value::U64(0), strings(&ids), Value::Bool(false), Value::Bool(true)], Some(progress)).map(|_| ())
    }

    fn update(&mut self, names: &[String], progress: OnProgress) -> OpResult<()> {
        self.fresh(progress, |pk, progress| {
            progress(&Progress { stage: Stage::Resolving, can_cancel: false, ..Default::default() });
            let out = pk.run("GetUpdates", vec![Value::U64(FILTER_NONE)], None)?;
            let ids: Vec<String> = out.packages.into_iter().filter(|p| !blocked(p.0)).map(|p| p.1).filter(|id| names.is_empty() || names.iter().any(|n| n == split_id(id).0)).collect();
            if ids.is_empty() {
                return Ok(());
            }
            pk.run("UpdatePackages", vec![Value::U64(ONLY_TRUSTED), strings(&ids)], Some(progress)).map(|_| ())
        })
    }

    fn refresh(&mut self, progress: OnProgress) -> OpResult<()> {
        self.run("RefreshCache", vec![Value::Bool(false)], Some(progress)).map(|_| ())
    }
}

trait OrIfEmpty {
    fn or_if_empty(self, other: String) -> String;
}

impl OrIfEmpty for String {
    fn or_if_empty(self, other: String) -> String {
        if self.is_empty() {
            other
        } else {
            self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_ids() {
        assert_eq!(split_id("gimp;2.10.38-1;amd64;debian-main"), ("gimp", "2.10.38-1", "amd64", "debian-main"));
        assert_eq!(split_id("x"), ("x", "", "", ""));
        assert_eq!(stage_of(31), Stage::Authorizing);
        assert_eq!(stage_of(8), Stage::Downloading);
    }
}
