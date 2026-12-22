//! Alpine: apk-polkit-rs (`dev.Cogitri.apkPolkit2`) over D-Bus.
//!
//! The service changes the system (add, delete, upgrade packages, update the
//! repositories) after asking polkit; its calls return when the work is done,
//! with `ProgressNotification` signals on the way. It has no search, so the
//! installed database (`/lib/apk/db/installed`) and the repository indexes
//! apk keeps (`/var/cache/apk/APKINDEX.*.tar.gz`) are read directly, read only.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{Backend, Kind, OnProgress, OpError, OpResult, Package, Progress, Stage, Update};
use crate::bus::{strings, Conn, Value};

pub const NAME: &str = "dev.Cogitri.apkPolkit2";
pub const PATH: &str = "/dev/Cogitri/apkPolkit2";
pub const IFACE: &str = "dev.Cogitri.apkPolkit2";

// Details flags.
pub const DESCRIPTION: u32 = 1;
pub const INSTALLED_SIZE: u32 = 1 << 1;
pub const VERSION: u32 = 1 << 2;
pub const LICENSE: u32 = 1 << 3;
pub const PACKAGE_STATE: u32 = 1 << 4;
pub const SIZE: u32 = 1 << 5;
pub const STAGING_VERSION: u32 = 1 << 6;
pub const URL: u32 = 1 << 7;

// Package states.
pub const STATE_INSTALLED: u32 = 1;
pub const STATE_UPGRADABLE: u32 = 4;

/// How long a change may take (big upgrades on a slow line).
const LONG: Duration = Duration::from_secs(3 * 3600);

/// One record of an apk database or index (`P:`, `V:`, `T:`, ...).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Record {
    pub name: String,
    pub version: String,
    pub summary: String,
    pub url: String,
    pub license: String,
    pub size: u64,
    pub installed_size: u64,
}

/// Parses apk's text database format: records separated by blank lines,
/// one `X:value` field per line.
pub fn parse_db(text: &str) -> Vec<Record> {
    let mut out = Vec::new();
    let mut r = Record::default();
    for line in text.lines().chain(std::iter::once("")) {
        if line.trim().is_empty() {
            if !r.name.is_empty() {
                out.push(std::mem::take(&mut r));
            }
            r = Record::default();
            continue;
        }
        let Some((k, v)) = line.split_once(':') else { continue };
        match k {
            "P" => r.name = v.to_string(),
            "V" => r.version = v.to_string(),
            "T" => r.summary = v.to_string(),
            "U" => r.url = v.to_string(),
            "L" => r.license = v.to_string(),
            "S" => r.size = v.parse().unwrap_or(0),
            "I" => r.installed_size = v.parse().unwrap_or(0),
            _ => {}
        }
    }
    out
}

/// The `APKINDEX` text inside an `APKINDEX.tar.gz` (a signature stream and
/// the index stream, gzip members one after the other).
pub fn read_index(path: &Path) -> Option<String> {
    let f = std::fs::File::open(path).ok()?;
    let gz = flate2::read::MultiGzDecoder::new(std::io::BufReader::new(f));
    let mut ar = tar::Archive::new(gz);
    ar.set_ignore_zeros(true);
    for e in ar.entries().ok()? {
        let mut e = e.ok()?;
        if e.path().ok()?.to_string_lossy() == "APKINDEX" {
            let mut s = String::new();
            e.read_to_string(&mut s).ok()?;
            return Some(s);
        }
    }
    None
}

pub struct Apk {
    c: Conn,
    root: PathBuf,
}

impl Apk {
    pub fn new(mut c: Conn, root: PathBuf) -> Apk {
        c.timeout = Duration::from_secs(120);
        Apk { c, root }
    }

    fn err(e: crate::bus::Error) -> OpError {
        let denied = e.name.contains("NotAuthorized") || e.name.contains("AccessDenied") || e.message.contains("authoriz");
        if denied {
            OpError::refused(e.to_string(), true)
        } else {
            OpError::new(e.to_string())
        }
    }

    fn change(&mut self, member: &str, args: Vec<Value>, stage: Stage, progress: OnProgress) -> OpResult<()> {
        // apk-polkit-rs cannot be cancelled once called, and polkit refuses at
        // once without an agent: say so before asking.
        if crate::agent::state() == crate::agent::State::Missing {
            return Err(OpError::no_agent());
        }
        let mut p = Progress { stage: Stage::Authorizing, can_cancel: false, ..Default::default() };
        progress(&p);
        p.stage = stage;
        let rule = format!("type='signal',interface='{IFACE}',member='ProgressNotification'");
        let _ = self.c.add_match(&rule);
        let r = self.c.call_watch(NAME, PATH, IFACE, member, args, LONG, |m| {
            if m.member == "ProgressNotification" {
                p.percent = m.body.first().and_then(Value::as_i64).map(|v| v.clamp(0, 100) as u8);
                progress(&p);
            }
        });
        let _ = self.c.remove_match(&rule);
        r.map(|_| ()).map_err(Apk::err)
    }

    fn index_records(&self) -> Vec<Record> {
        let mut out = Vec::new();
        for dir in ["var/cache/apk", "etc/apk/cache"] {
            let Ok(rd) = std::fs::read_dir(self.root.join(dir)) else { continue };
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().to_string();
                if n.starts_with("APKINDEX.") && n.ends_with(".tar.gz") {
                    if let Some(t) = read_index(&e.path()) {
                        out.extend(parse_db(&t));
                    }
                }
            }
            if !out.is_empty() {
                break;
            }
        }
        out
    }

    fn details_of(&mut self, names: &[String], flags: u32) -> OpResult<Vec<Value>> {
        let r = self.c.call(NAME, PATH, IFACE, "GetPackagesDetails", vec![strings(names), Value::U32(flags)]).map_err(Apk::err)?;
        Ok(r.into_iter().next().map(|v| v.items().to_vec()).unwrap_or_default())
    }
}

fn pkg_of(v: &Value) -> Package {
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let n = |k: &str| v.get(k).and_then(Value::as_i64).unwrap_or(0).max(0) as u64;
    Package {
        name: s("name"),
        version: s("version"),
        summary: s("description"),
        description: s("description"),
        url: s("url"),
        license: s("license"),
        size: n("size"),
        installed_size: n("installed_size"),
        installed: n("package_state") as u32 == STATE_INSTALLED || n("package_state") as u32 == STATE_UPGRADABLE,
    }
}

impl Backend for Apk {
    fn kind(&self) -> Kind {
        Kind::Apk
    }

    fn describe(&mut self) -> String {
        "apk-polkit-rs".into()
    }

    fn installed(&mut self) -> OpResult<HashMap<String, String>> {
        let text = std::fs::read_to_string(self.root.join("lib/apk/db/installed")).map_err(|e| OpError::new(format!("apk database: {e}")))?;
        Ok(parse_db(&text).into_iter().map(|r| (r.name, r.version)).collect())
    }

    fn updates(&mut self) -> OpResult<Vec<Update>> {
        let r = self.c.call(NAME, PATH, IFACE, "ListUpgradablePackages", vec![Value::U32(VERSION | STAGING_VERSION | SIZE)]).map_err(Apk::err)?;
        let list = r.into_iter().next().map(|v| v.items().to_vec()).unwrap_or_default();
        Ok(list
            .iter()
            .filter(|v| v.get("error").is_none())
            .map(|v| {
                let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                Update { name: s("name"), from: s("version"), to: s("staging_version"), size: v.get("size").and_then(Value::as_i64).unwrap_or(0).max(0) as u64 }
            })
            .collect())
    }

    fn search(&mut self, terms: &str) -> OpResult<Vec<Package>> {
        let words: Vec<String> = terms.split_whitespace().map(|w| w.to_lowercase()).collect();
        if words.is_empty() {
            return Ok(Vec::new());
        }
        let installed = self.installed().unwrap_or_default();
        let mut v: Vec<Package> = self
            .index_records()
            .into_iter()
            .filter(|r| {
                let hay = format!("{} {}", r.name, r.summary).to_lowercase();
                words.iter().all(|w| hay.contains(w.as_str()))
            })
            .map(|r| Package { installed: installed.contains_key(&r.name), name: r.name, version: r.version, summary: r.summary, url: r.url, license: r.license, size: r.size, installed_size: r.installed_size, ..Default::default() })
            .collect();
        v.sort_by(|a, b| (!a.name.starts_with(&words[0])).cmp(&!b.name.starts_with(&words[0])).then_with(|| a.name.cmp(&b.name)));
        v.dedup_by(|a, b| a.name == b.name);
        v.truncate(200);
        Ok(v)
    }

    fn details(&mut self, names: &[String]) -> OpResult<Vec<Package>> {
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let list = self.details_of(names, DESCRIPTION | INSTALLED_SIZE | VERSION | LICENSE | PACKAGE_STATE | SIZE | URL)?;
        Ok(list.iter().filter(|v| v.get("error").is_none()).map(pkg_of).collect())
    }

    fn install(&mut self, names: &[String], progress: OnProgress) -> OpResult<()> {
        self.change("AddPackages", vec![strings(names)], Stage::Installing, progress)
    }

    fn remove(&mut self, names: &[String], progress: OnProgress) -> OpResult<()> {
        self.change("DeletePackages", vec![strings(names)], Stage::Removing, progress)
    }

    fn update(&mut self, names: &[String], progress: OnProgress) -> OpResult<()> {
        let names: Vec<String> = if names.is_empty() { self.updates()?.into_iter().map(|u| u.name).collect() } else { names.to_vec() };
        if names.is_empty() {
            return Ok(());
        }
        self.change("UpgradePackages", vec![strings(&names)], Stage::Updating, progress)
    }

    fn refresh(&mut self, progress: OnProgress) -> OpResult<()> {
        self.change("UpdateRepositories", vec![], Stage::Refreshing, progress)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_database() {
        let db = "C:Q1abc=\nP:gimp\nV:2.10.38-r2\nA:x86_64\nS:20000000\nI:90000000\nT:GNU Image Manipulation Program\nU:https://www.gimp.org/\nL:GPL-3.0-or-later\n\nP:foot\nV:1.20.2-r0\nT:Fast Wayland terminal\n";
        let r = parse_db(db);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].name, "gimp");
        assert_eq!(r[0].size, 20000000);
        assert_eq!(r[1].summary, "Fast Wayland terminal");
    }
}
