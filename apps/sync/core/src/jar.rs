//! Sign-ins for another computer: the browser's cookies of the sites a person chose,
//! handed over once. They are no item of sync: no document of the group ever holds one,
//! and nothing here writes one anywhere but into the other browser's own store.
//!
//! Chromium (Qt WebEngine) keeps them in an SQLite file and reads it when it starts. The
//! rows are carried over as they are, column by column, so a cookie keeps its partition,
//! SameSite, HttpOnly, its scheme and port, and when it ends. No interface of Qt gives
//! all of that. The file is written only while the browser is closed: a running one has
//! read it already, would not see the new rows, and writes its own over them.
//!
//! Cookies that last until the browser is closed are in the file too, but a browser that
//! starts drops them. So they go to the other one beside the file ([`Passing`]), and it
//! takes them when it starts. (Qt's own list of cookies does not tell of them.)

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use lite_compat::db::{Db, Value};
use serde::{Deserialize, Serialize};

use crate::browser::whole;

/// The most one handing over carries.
pub const JAR_MAX: usize = 4 * 1024 * 1024;
const ROWS_MAX: usize = 5000;
/// Names are of the sites, for the person to choose from.
pub const SITES_MAX: usize = 3000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Cell {
    Int(i64),
    Text(String),
}

/// A cookie as Chromium's table has it.
pub type Row = BTreeMap<String, Cell>;

/// One that ends with the session, as Qt can take it. Qt cannot be told a partition, so
/// what is of one is left out.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Passing {
    pub name: String,
    pub value: String,
    /// With a dot in front for a whole domain, without one for a single host.
    pub domain: String,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    /// `lax`, `strict`, `none`, or nothing when the site did not say.
    pub same_site: String,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Jar {
    pub rows: Vec<Row>,
    pub passing: Vec<Passing>,
}

impl std::fmt::Debug for Jar {
    /// Never a name or a value.
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{} cookies", self.len())
    }
}

/// The columns that travel. (`encrypted_value` does not: Qt WebEngine does not use it, and
/// its key is one computer's.)
const TEXTS: [&str; 5] = ["host_key", "top_frame_site_key", "name", "value", "path"];
const INTS: [&str; 14] = [
    "creation_utc", "expires_utc", "is_secure", "is_httponly", "last_access_utc", "has_expires", "is_persistent", "priority", "samesite", "source_scheme", "source_port", "last_update_utc", "source_type", "has_cross_site_ancestor",
];

/// Chromium's time: µs since 1601.
fn chromium(now: u64) -> i64 {
    (now as i64 + 11_644_473_600_000) * 1000
}

/// How a browser that starts next is given those of the session: written here (0600, in
/// memory, `$XDG_RUNTIME_DIR/lite`), read and deleted by it, or by lite-sync after ten
/// minutes.
pub const IN: &str = "browser-cookies-in.json";

/// Whether the browser has a place for cookies yet: it makes it when it first runs.
pub fn is_there(path: &Path) -> bool {
    open(path).is_some()
}

/// The site a host belongs to, by the public suffix list: `example.co.uk`.
pub fn site_of(host: &str) -> Option<String> {
    let host = host.trim_start_matches('.').to_ascii_lowercase();
    let good = !host.is_empty() && host.len() <= 253 && host.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._:[]".contains(&b));
    if !good {
        return None;
    }
    if host.parse::<std::net::IpAddr>().is_ok() || !host.contains('.') || host.contains(['[', ':']) {
        return Some(host);
    }
    Some(psl::domain_str(&host).unwrap_or(&host).to_string())
}

fn text<'a>(r: &'a Row, k: &str) -> &'a str {
    match r.get(k) {
        Some(Cell::Text(s)) => s,
        _ => "",
    }
}

fn int(r: &Row, k: &str) -> i64 {
    match r.get(k) {
        Some(Cell::Int(n)) => *n,
        _ => 0,
    }
}

fn open(path: &Path) -> Option<(Db, Vec<String>)> {
    if !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() > 0) {
        return None;
    }
    let db = Db::open(&format!("sqlite://{}", path.display())).ok()?;
    let columns: Vec<String> = db.query("SELECT name FROM pragma_table_info('cookies')", &[]).ok()?.into_iter().filter_map(|r| match r.into_iter().next() {
        Some(Value::Text(t)) => Some(t),
        _ => None,
    }).collect();
    // Another program's table, or one of a Chromium that keeps them otherwise.
    ["host_key", "top_frame_site_key", "name", "value", "path", "creation_utc", "expires_utc", "is_persistent"].iter().all(|c| columns.iter().any(|h| h == c)).then_some((db, columns))
}

/// The rows of the browser's file that are good now, of `sites` or of all. `since` is when
/// the running browser started: a session's cookies from before are over, and all are when
/// it is closed.
fn rows(path: &Path, sites: Option<&BTreeSet<String>>, now: u64, since: Option<u64>) -> Option<Vec<Row>> {
    let (db, have) = open(path)?;
    let cols: Vec<&str> = TEXTS.iter().chain(&INTS).copied().filter(|c| have.iter().any(|h| h == c)).collect();
    let sql = format!("SELECT {} FROM cookies WHERE (is_persistent = 1 AND expires_utc > ?1) OR (is_persistent = 0 AND top_frame_site_key = '' AND creation_utc >= ?2)", cols.join(", "));
    let all = db.query(&sql, &[Value::Int(chromium(now)), Value::Int(since.map_or(i64::MAX, chromium))]).ok()?;
    let row = |r: Vec<Value>| -> Row {
        cols.iter().zip(r).filter_map(|(c, v)| match v {
            Value::Int(n) => Some((c.to_string(), Cell::Int(n))),
            Value::Text(t) => Some((c.to_string(), Cell::Text(t))),
            _ => None,
        }).collect()
    };
    let wanted = |r: &Row| site_of(text(r, "host_key")).is_some_and(|s| sites.is_none_or(|w| w.contains(&s)));
    // (A value Chromium sealed with a key of this computer opens on no other.)
    Some(all.into_iter().map(row).filter(|r| wanted(r) && !text(r, "value").is_empty()).collect())
}

/// The sites that have something to hand over.
pub fn sites(path: &Path, now: u64, since: Option<u64>) -> Option<Vec<String>> {
    let out: BTreeSet<String> = rows(path, None, now, since)?.iter().filter_map(|r| site_of(text(r, "host_key"))).collect();
    Some(out.into_iter().take(SITES_MAX).collect())
}

impl Jar {
    /// The cookies of `sites` in the browser's file.
    pub fn fill(path: &Path, sites: &BTreeSet<String>, now: u64, since: Option<u64>) -> Option<Jar> {
        let (rows, passing): (Vec<Row>, Vec<Row>) = rows(path, Some(sites), now, since)?.into_iter().partition(|r| int(r, "is_persistent") == 1);
        let passing = passing.iter().map(Passing::of).filter(|p| p.is_sound(sites)).collect();
        Some(Jar { rows, passing })
    }

    pub fn len(&self) -> usize {
        self.rows.len() + self.passing.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Only what was offered, only columns that are known, nothing that ended.
    pub fn check(&self, offered: &BTreeSet<String>, now: u64) -> bool {
        let clean = |s: &str| s.len() <= 8192 && !s.contains(|c: char| c.is_control());
        let good = |r: &Row| {
            let known = r.iter().all(|(k, v)| match v {
                Cell::Text(t) => TEXTS.contains(&k.as_str()) && clean(t),
                Cell::Int(_) => INTS.contains(&k.as_str()),
            });
            known && !text(r, "name").contains([';', '=']) && text(r, "path").starts_with('/') && site_of(text(r, "host_key")).is_some_and(|s| offered.contains(&s)) && int(r, "is_persistent") == 1 && int(r, "expires_utc") > chromium(now) && (-1..=2).contains(&int(r, "samesite"))
        };
        self.len() <= ROWS_MAX && self.rows.iter().all(good) && self.passing.iter().all(|p| p.is_sound(offered))
    }

    /// Puts the lasting ones into the browser's file; the browser must be closed. What the
    /// file had of the same sites gives way: half of one sign-in and half of another is
    /// none. All or nothing.
    pub fn pour(&self, path: &Path, sites: &BTreeSet<String>) -> Result<usize, String> {
        let (db, have) = open(path).ok_or("no cookies file")?;
        whole(&db, || {
            for r in db.query("SELECT DISTINCT host_key FROM cookies", &[])? {
                let Some(Value::Text(host)) = r.into_iter().next() else { continue };
                if site_of(&host).is_some_and(|s| sites.contains(&s)) {
                    db.execute("DELETE FROM cookies WHERE host_key = ?1", &[Value::text(host)])?;
                }
            }
            for r in &self.rows {
                let (mut cols, mut vals) = (Vec::new(), Vec::new());
                for c in &have {
                    let v = match r.get(c) {
                        Some(Cell::Int(n)) => Value::Int(*n),
                        Some(Cell::Text(t)) => Value::text(t.clone()),
                        // A column only this browser's version has.
                        None if c == "encrypted_value" => Value::Blob(Vec::new()),
                        None if c == "last_update_utc" => Value::Int(int(r, "creation_utc")),
                        None if c == "has_cross_site_ancestor" => Value::Int(i64::from(is_across(r))),
                        None if TEXTS.contains(&c.as_str()) => Value::text(""),
                        None if INTS.contains(&c.as_str()) => Value::Int(0),
                        // One nobody here knows: its own default is right, or the row is refused.
                        None => continue,
                    };
                    cols.push(c.as_str());
                    vals.push(v);
                }
                let marks: Vec<String> = (1..=vals.len()).map(|i| format!("?{i}")).collect();
                db.execute(&format!("INSERT OR REPLACE INTO cookies ({}) VALUES ({})", cols.join(", "), marks.join(", ")), &vals)?;
            }
            Ok(self.rows.len())
        })
        .map_err(|e| e.to_string())
    }
}

/// A partitioned cookie of another site than the page it is embedded in.
fn is_across(r: &Row) -> bool {
    let page = text(r, "top_frame_site_key");
    let host = page.split_once("://").map_or("", |(_, h)| h);
    !page.is_empty() && site_of(host) != site_of(text(r, "host_key"))
}

impl Passing {
    fn of(r: &Row) -> Passing {
        let same_site = match int(r, "samesite") {
            0 => "none",
            1 => "lax",
            2 => "strict",
            _ => "",
        };
        let t = |k| text(r, k).to_string();
        Passing { name: t("name"), value: t("value"), domain: t("host_key"), path: t("path"), secure: int(r, "is_secure") != 0, http_only: int(r, "is_httponly") != 0, same_site: same_site.into() }
    }

    fn is_sound(&self, sites: &BTreeSet<String>) -> bool {
        let clean = |s: &str| s.len() <= 8192 && !s.contains(|c: char| c.is_control() || c == ';');
        !self.name.contains('=') && [&self.name, &self.value, &self.path].iter().all(|s| clean(s)) && self.path.starts_with('/') && ["", "lax", "strict", "none"].contains(&self.same_site.as_str()) && site_of(&self.domain).is_some_and(|s| sites.contains(&s))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_900_000_000_000;

    /// Chromium's table: of the Qt of Debian 13, and of a newer one.
    fn made(path: &Path, newer: bool) -> Db {
        let db = Db::open(&format!("sqlite://{}", path.display())).unwrap();
        let more = if newer { ", source_type INTEGER NOT NULL DEFAULT 0, has_cross_site_ancestor INTEGER NOT NULL DEFAULT 0" } else { "" };
        db.execute(&format!("CREATE TABLE cookies (creation_utc INTEGER NOT NULL, host_key TEXT NOT NULL, top_frame_site_key TEXT NOT NULL, name TEXT NOT NULL, value TEXT NOT NULL, encrypted_value BLOB NOT NULL, path TEXT NOT NULL, expires_utc INTEGER NOT NULL, is_secure INTEGER NOT NULL, is_httponly INTEGER NOT NULL, last_access_utc INTEGER NOT NULL, has_expires INTEGER NOT NULL, is_persistent INTEGER NOT NULL, priority INTEGER NOT NULL, samesite INTEGER NOT NULL, source_scheme INTEGER NOT NULL, source_port INTEGER NOT NULL, last_update_utc INTEGER NOT NULL{more})"), &[]).unwrap();
        let key = if newer { "host_key, top_frame_site_key, has_cross_site_ancestor, name, path, source_scheme, source_port" } else { "host_key, top_frame_site_key, name, path, source_scheme, source_port" };
        db.execute(&format!("CREATE UNIQUE INDEX cookies_unique_index ON cookies({key})"), &[]).unwrap();
        db
    }

    fn bake(db: &Db, host: &str, part: &str, name: &str, value: &str, ends: u64) {
        db.execute("INSERT INTO cookies (creation_utc, host_key, top_frame_site_key, name, value, encrypted_value, path, expires_utc, is_secure, is_httponly, last_access_utc, has_expires, is_persistent, priority, samesite, source_scheme, source_port, last_update_utc) VALUES (5, ?1, ?2, ?3, ?4, x'', '/', ?5, 1, 1, 6, 1, 1, 1, 2, 2, 443, 7)", &[Value::text(host), Value::text(part), Value::text(name), Value::text(value), Value::Int(chromium(ends))]).unwrap();
    }

    fn set(s: &[&str]) -> BTreeSet<String> {
        s.iter().map(|s| s.to_string()).collect()
    }

    fn passing(domain: &str, same_site: &str) -> Passing {
        Passing { name: "sid".into(), value: "PASSING".into(), domain: domain.into(), path: "/".into(), secure: true, http_only: true, same_site: same_site.into() }
    }

    #[test]
    fn sites_are_what_people_call_one() {
        for (host, site) in [(".accounts.example.com", "example.com"), ("shop.example.co.uk", "example.co.uk"), ("one.github.io", "one.github.io"), ("192.168.1.4", "192.168.1.4"), ("localhost", "localhost")] {
            assert_eq!(site_of(host).as_deref(), Some(site));
        }
        assert_eq!(site_of("a b"), None);
    }

    #[test]
    fn a_cookie_arrives_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let (pa, pb) = (dir.path().join("a"), dir.path().join("b"));
        let (a, b) = (made(&pa, false), made(&pb, true));
        bake(&a, ".example.com", "", "sid", "ONE", NOW + 1000);
        bake(&a, "embed.example.com", "https://page.example.org", "part", "TWO", NOW + 1000);
        bake(&a, ".example.com", "", "old", "ENDED", NOW - 1000);
        bake(&a, ".other.example.net", "", "sid", "OTHER", NOW + 1000);
        // Of this session, of the one before, and one of a partition.
        for (host, part, value, made) in [("login.example.com", "", "PASSING", NOW - 10), ("login.example.com", "", "OVER", NOW - 100), ("login.example.edu", "", "PASSING", NOW - 10), ("login.example.com", "https://page.example.org", "SPLIT", NOW - 10)] {
            bake(&a, host, part, value, value, 0);
            a.execute("UPDATE cookies SET is_persistent = 0, has_expires = 0, expires_utc = 0, creation_utc = ?1 WHERE host_key = ?2 AND name = ?3", &[Value::Int(chromium(made)), Value::text(host), Value::text(value)]).unwrap();
        }
        let since = Some(NOW - 50);
        bake(&b, ".example.com", "", "sid", "STALE", NOW + 1000);
        bake(&b, "www.example.com", "", "left", "STALE", NOW + 1000);
        bake(&b, ".mine.example.org", "", "sid", "MINE", NOW + 1000);
        assert_eq!(sites(&pa, NOW, since).unwrap(), ["example.com", "example.edu", "example.net"]);
        assert_eq!(sites(&pa, NOW, None).unwrap(), ["example.com", "example.net"], "a closed browser has no session");
        let chosen = set(&["example.com"]);
        let jar = Jar::fill(&pa, &chosen, NOW, since).unwrap();
        assert_eq!(jar.rows.len(), 2, "nothing ended, nothing of another site");
        assert_eq!(jar.passing, [Passing { name: "PASSING".into(), ..passing("login.example.com", "strict") }], "not of the session before, not of a partition");
        assert!(jar.check(&chosen, NOW));
        assert_eq!(jar.pour(&pb, &chosen), Ok(2));
        let got = b.query("SELECT name, value, host_key, top_frame_site_key, is_httponly, is_secure, samesite, expires_utc, source_port, has_cross_site_ancestor FROM cookies ORDER BY value", &[]).unwrap();
        let t = |s: &str| Value::text(s);
        let i = Value::Int;
        let ends = chromium(NOW + 1000);
        assert_eq!(got[1], [t("sid"), t("ONE"), t(".example.com"), t(""), i(1), i(1), i(2), i(ends), i(443), i(0)]);
        assert_eq!(got[2], [t("part"), t("TWO"), t("embed.example.com"), t("https://page.example.org"), i(1), i(1), i(2), i(ends), i(443), i(1)]);
        assert_eq!((got.len(), &got[0][1]), (3, &t("MINE")), "the other sites stay, the stale ones went");
        // The sender's own stay.
        assert_eq!(a.query("SELECT 1 FROM cookies", &[]).unwrap().len(), 8);
    }

    #[test]
    fn what_was_not_offered_is_refused() {
        let good = |host: &str| -> Row {
            [("host_key", Cell::Text(host.into())), ("name", Cell::Text("sid".into())), ("value", Cell::Text("x".into())), ("path", Cell::Text("/".into())), ("is_persistent", Cell::Int(1)), ("expires_utc", Cell::Int(chromium(NOW + 1000))), ("samesite", Cell::Int(1))].into_iter().map(|(k, v)| (k.to_string(), v)).collect()
        };
        let offered = set(&["example.com"]);
        let check = |r: Row| Jar { rows: vec![r], passing: vec![] }.check(&offered, NOW);
        assert!(check(good("a.example.com")));
        assert!(!check(good("bank.example.org")));
        for (k, v) in [("expires_utc", Cell::Int(chromium(NOW - 1))), ("evil, x", Cell::Int(1)), ("value", Cell::Text("a\nb".into())), ("path", Cell::Text("x".into())), ("name", Cell::Int(1)), ("encrypted_value", Cell::Text("x".into()))] {
            let mut r = good("example.com");
            r.insert(k.into(), v);
            assert!(!check(r), "{k}");
        }
        assert!(!Jar { rows: vec![], passing: vec![passing("bank.example.org", "")] }.check(&offered, NOW));
    }

    #[test]
    fn no_file_no_harm_and_nothing_is_shown() {
        let dir = tempfile::tempdir().unwrap();
        assert!(sites(&dir.path().join("none"), NOW, None).is_none());
        std::fs::write(dir.path().join("odd"), "not a database").unwrap();
        assert!(Jar::default().pour(&dir.path().join("odd"), &set(&["example.com"])).is_err());
        let jar = Jar { rows: vec![], passing: vec![passing("example.com", "")] };
        assert_eq!(format!("{jar:?}"), "1 cookies");
    }
}
