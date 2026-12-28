//! CalDAV (RFC 4791) accounts and two-way sync.
//!
//! An account is a server URL, a user name and a password (encrypted at rest,
//! see `crypto.rs`). Discovery follows the standard path: the URL itself (or
//! `/.well-known/caldav`) → `current-user-principal` → `calendar-home-set` →
//! the calendar collections that hold VEVENTs. Each one becomes a local
//! calendar (`account_id` + `remote_url`).
//!
//! Sync of one calendar, in this order:
//! 1. deletions made here (tombstones) → `DELETE` with `If-Match`;
//! 2. local changes (`dirty` rows, one resource per UID) → `PUT` with
//!    `If-Match` (or `If-None-Match: *` for new ones). A `412` means the
//!    server changed it too: the server copy wins and is pulled below;
//! 3. when the collection's CTag changed (or is unknown): list every
//!    resource's ETag (`PROPFIND` depth 1), fetch the new and changed ones
//!    with `calendar-multiget` (falling back to `GET`), and drop local
//!    copies of resources the server no longer has.
//!
//! Limits (docs/README.md): Basic authentication only, the whole calendar is
//! compared on each pull (no sync-token), VTODO/VJOURNAL are ignored, the
//! server copy wins a conflict.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderValue};
use reqwest::{Method, StatusCode};
use serde_json::{json, Value as Json};
use url::Url;

use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::{as_int, as_text};

use crate::store::{self, Origin, PALETTE};

const DAV: &str = "DAV:";
const CALDAV: &str = "urn:ietf:params:xml:ns:caldav";
const CS: &str = "http://calendarserver.org/ns/";
const APPLE: &str = "http://apple.com/ns/ical/";
const MULTIGET_BATCH: usize = 50;

/* ── Accounts ──────────────────────────────────────────────── */

#[derive(Debug, Clone)]
pub struct Account {
    pub id: String,
    pub user_id: String,
    pub name: String,
    pub url: String,
    pub username: String,
    /// Decrypted; never serialized.
    pub password: String,
    pub sync_minutes: i64,
    pub last_sync: String,
    pub last_error: String,
}

impl Account {
    pub fn to_json(&self) -> Json {
        json!({
            "account_id": self.id,
            "name": self.name,
            "url": self.url,
            "username": self.username,
            "sync_minutes": self.sync_minutes,
            "last_sync": self.last_sync,
            "last_error": self.last_error,
            "syncing": is_syncing(&self.id),
        })
    }
}

const ACCOUNT_COLS: &str = "id, user_id, name, url, username, password, sync_minutes, last_sync, last_error";

fn account_from_row(db: &Db, r: &[Value]) -> Account {
    let id = as_text(&r[0]);
    let stored = as_text(&r[5]);
    let password = crate::crypto::decrypt(&stored).unwrap_or_default();
    // Rows written in plaintext (never by this code, but be safe) are
    // encrypted the first time they are read.
    if !stored.is_empty() && !crate::crypto::is_encrypted(&stored) {
        if let Ok(enc) = crate::crypto::encrypt(&password) {
            let _ = db.execute("UPDATE calendar_accounts SET password = ?1 WHERE id = ?2", &[Value::text(enc), Value::text(&id)]);
        }
    }
    Account {
        id,
        user_id: as_text(&r[1]),
        name: as_text(&r[2]),
        url: as_text(&r[3]),
        username: as_text(&r[4]),
        password,
        sync_minutes: as_int(&r[6]),
        last_sync: as_text(&r[7]),
        last_error: as_text(&r[8]),
    }
}

pub fn list_accounts(db: &Db, uid: &str) -> Result<Vec<Account>, AppError> {
    let rows = db.query(
        &format!("SELECT {ACCOUNT_COLS} FROM calendar_accounts WHERE user_id = ?1 ORDER BY created_at"),
        &[Value::text(uid)],
    )?;
    Ok(rows.iter().map(|r| account_from_row(db, r)).collect())
}

pub fn get_account(db: &Db, uid: &str, id_or_name: &str) -> Result<Account, AppError> {
    let key = id_or_name.trim();
    list_accounts(db, uid)?
        .into_iter()
        .find(|a| a.id == key || a.name.eq_ignore_ascii_case(key) || a.url.eq_ignore_ascii_case(key))
        .ok_or_else(|| AppError::NotFound("CalDAV account not found".into()))
}

fn all_accounts(db: &Db) -> Result<Vec<Account>, AppError> {
    let rows = db.query(&format!("SELECT {ACCOUNT_COLS} FROM calendar_accounts ORDER BY created_at"), &[])?;
    Ok(rows.iter().map(|r| account_from_row(db, r)).collect())
}

/// Validate and normalize a server URL (https, or http for a local server).
pub fn normalize_url(raw: &str) -> Result<Url, AppError> {
    let t = raw.trim();
    let with_scheme = if t.contains("://") { t.to_string() } else { format!("https://{t}") };
    let mut url = Url::parse(&with_scheme).map_err(|_| AppError::BadRequest(format!("invalid server URL \"{t}\"")))?;
    if !matches!(url.scheme(), "https" | "http") {
        return Err(AppError::BadRequest("the server URL must start with https://".into()));
    }
    if url.host_str().is_none() {
        return Err(AppError::BadRequest(format!("invalid server URL \"{t}\"")));
    }
    if !url.path().ends_with('/') && !url.path().ends_with(".ics") {
        let p = format!("{}/", url.path());
        url.set_path(&p);
    }
    Ok(url)
}

pub struct NewAccount<'a> {
    pub name: &'a str,
    pub url: &'a str,
    pub username: &'a str,
    pub password: &'a str,
    pub sync_minutes: Option<i64>,
}

/// Store a new account (the password encrypted). Discovery and the first
/// sync are the caller's next step.
pub fn add_account(db: &Db, uid: &str, a: &NewAccount<'_>) -> Result<Account, AppError> {
    let url = normalize_url(a.url)?;
    let name = if a.name.trim().is_empty() {
        url.host_str().unwrap_or("CalDAV").to_string()
    } else {
        a.name.trim().chars().take(100).collect()
    };
    let enc = crate::crypto::encrypt(a.password)?;
    let id = uuid::Uuid::new_v4().to_string();
    let minutes = a.sync_minutes.unwrap_or(15).clamp(5, 24 * 60);
    db.execute(
        "INSERT INTO calendar_accounts (id, user_id, name, url, username, password, sync_minutes) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        &[
            Value::text(&id),
            Value::text(uid),
            Value::text(&name),
            Value::text(url.as_str()),
            Value::text(a.username.trim()),
            Value::text(enc),
            Value::Int(minutes),
        ],
    )?;
    get_account(db, uid, &id)
}

pub fn update_account(
    db: &Db,
    uid: &str,
    id: &str,
    name: Option<&str>,
    password: Option<&str>,
    sync_minutes: Option<i64>,
) -> Result<Account, AppError> {
    let acc = get_account(db, uid, id)?;
    let name = name.map(str::trim).filter(|n| !n.is_empty()).map(|n| n.chars().take(100).collect()).unwrap_or(acc.name.clone());
    let minutes = sync_minutes.unwrap_or(acc.sync_minutes).clamp(5, 24 * 60);
    db.execute(
        "UPDATE calendar_accounts SET name = ?1, sync_minutes = ?2 WHERE id = ?3",
        &[Value::text(&name), Value::Int(minutes), Value::text(&acc.id)],
    )?;
    if let Some(p) = password.filter(|p| !p.is_empty()) {
        let enc = crate::crypto::encrypt(p)?;
        db.execute("UPDATE calendar_accounts SET password = ?1 WHERE id = ?2", &[Value::text(enc), Value::text(&acc.id)])?;
    }
    get_account(db, uid, &acc.id)
}

/// Remove an account and its calendars (locally; the server keeps them).
pub fn remove_account(db: &Db, uid: &str, id: &str) -> Result<Account, AppError> {
    let acc = get_account(db, uid, id)?;
    for c in store::list_calendars(db, uid)?.into_iter().filter(|c| c.account_id == acc.id) {
        let ids = crate::search::ids_where(db, "calendar_id = ?1", &[Value::text(&c.id)]);
        db.execute("DELETE FROM calendar_events WHERE calendar_id = ?1", &[Value::text(&c.id)])?;
        crate::search::gone(uid, ids);
        db.execute("DELETE FROM calendar_tombstones WHERE calendar_id = ?1", &[Value::text(&c.id)])?;
        db.execute("DELETE FROM calendar_calendars WHERE id = ?1", &[Value::text(&c.id)])?;
    }
    db.execute("DELETE FROM calendar_accounts WHERE id = ?1", &[Value::text(&acc.id)])?;
    // The default calendar may have been one of them.
    store::ensure_default(db, uid)?;
    Ok(acc)
}

/* ── HTTP and WebDAV ───────────────────────────────────────── */

struct Client {
    http: reqwest::Client,
    username: String,
    password: String,
}

struct Resp {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
    url: Url,
}

fn method(name: &str) -> Method {
    Method::from_bytes(name.as_bytes()).unwrap_or(Method::GET)
}

/// Whether a redirect from `from` to `to` may be given the password: the same server,
/// or the same host once encrypted.
fn keeps_password(from: &Url, to: &Url) -> bool {
    from.host_str() == to.host_str() && ((from.scheme(), from.port_or_known_default()) == (to.scheme(), to.port_or_known_default()) || (from.scheme() == "http" && to.scheme() == "https" && to.port_or_known_default() == Some(443)))
}

impl Client {
    fn new(acc: &Account) -> Result<Client, String> {
        let http = reqwest::Client::builder()
            .user_agent("LiteAura-Calendar/1")
            .timeout(Duration::from_secs(45))
            .connect_timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| format!("http client: {e}"))?;
        Ok(Client { http, username: acc.username.clone(), password: acc.password.clone() })
    }

    /// One request, following redirects by hand so WebDAV methods and their
    /// bodies survive them (and credentials are only sent to the same host).
    async fn send(&self, verb: &str, url: &Url, headers: &[(&str, String)], body: Option<String>) -> Result<Resp, String> {
        let mut url = url.clone();
        let first = url.clone();
        for _ in 0..6 {
            let mut req = self.http.request(method(verb), url.clone());
            if keeps_password(&first, &url) && !self.username.is_empty() {
                req = req.basic_auth(&self.username, Some(&self.password));
            }
            for (k, v) in headers {
                if let Ok(hv) = HeaderValue::from_str(v) {
                    req = req.header(*k, hv);
                }
            }
            if let Some(b) = &body {
                req = req.body(b.clone());
            }
            let res = req.send().await.map_err(|e| describe_error(&e))?;
            let status = res.status();
            if status.is_redirection() {
                if let Some(loc) = res.headers().get("location").and_then(|l| l.to_str().ok()) {
                    let to = url.join(loc).map_err(|_| format!("bad redirect to {loc}"))?;
                    if url.scheme() == "https" && to.scheme() != "https" {
                        return Err("the server leads to an address that is not encrypted".into());
                    }
                    url = to;
                    continue;
                }
            }
            let headers = res.headers().clone();
            let body = res.text().await.unwrap_or_default();
            if status == StatusCode::UNAUTHORIZED {
                return Err("the server refused the user name or password".into());
            }
            return Ok(Resp { status, headers, body, url });
        }
        Err("too many redirects".into())
    }

    async fn propfind(&self, url: &Url, depth: &str, props: &str) -> Result<(Url, Vec<DavResponse>), String> {
        let body = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<d:propfind xmlns:d=\"DAV:\" xmlns:c=\"{CALDAV}\" xmlns:cs=\"{CS}\" xmlns:ic=\"{APPLE}\"><d:prop>{props}</d:prop></d:propfind>"
        );
        let r = self
            .send("PROPFIND", url, &[("Depth", depth.into()), ("Content-Type", "application/xml; charset=utf-8".into())], Some(body))
            .await?;
        if r.status.as_u16() != 207 {
            return Err(format!("PROPFIND {} answered {}", r.url, r.status));
        }
        Ok((r.url.clone(), parse_multistatus(&r.body)?))
    }

    async fn report(&self, url: &Url, body: String) -> Result<Vec<DavResponse>, String> {
        let r = self
            .send("REPORT", url, &[("Depth", "1".into()), ("Content-Type", "application/xml; charset=utf-8".into())], Some(body))
            .await?;
        if r.status.as_u16() != 207 {
            return Err(format!("REPORT answered {}", r.status));
        }
        parse_multistatus(&r.body)
    }
}

fn describe_error(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "the server did not answer in time".into()
    } else if e.is_connect() {
        "could not connect to the server".into()
    } else {
        format!("network error: {e}")
    }
}

/// What a `<d:response>` said about one resource (only 2xx propstats).
#[derive(Debug, Clone, Default)]
struct DavResponse {
    href: String,
    status_ok: bool,
    displayname: Option<String>,
    etag: Option<String>,
    ctag: Option<String>,
    color: Option<String>,
    calendar_data: Option<String>,
    resourcetypes: Vec<String>,
    principal: Option<String>,
    homes: Vec<String>,
    components: Vec<String>,
    privileges: Option<Vec<String>>,
}

fn parse_multistatus(body: &str) -> Result<Vec<DavResponse>, String> {
    let doc = roxmltree::Document::parse(body).map_err(|e| format!("the server sent invalid XML: {e}"))?;
    let mut out = Vec::new();
    for resp in doc.descendants().filter(|n| n.has_tag_name((DAV, "response"))) {
        let mut r = DavResponse::default();
        let mut any_status = false;
        for child in resp.children().filter(|n| n.is_element()) {
            if child.has_tag_name((DAV, "href")) && r.href.is_empty() {
                r.href = child.text().unwrap_or_default().trim().to_string();
            } else if child.has_tag_name((DAV, "status")) {
                any_status = true;
                r.status_ok = child.text().unwrap_or_default().contains(" 2");
            } else if child.has_tag_name((DAV, "propstat")) {
                let ok = child
                    .children()
                    .find(|n| n.has_tag_name((DAV, "status")))
                    .and_then(|n| n.text())
                    .map(|s| s.contains(" 2"))
                    .unwrap_or(true);
                if !ok {
                    continue;
                }
                r.status_ok = true;
                let Some(prop) = child.children().find(|n| n.has_tag_name((DAV, "prop"))) else { continue };
                for p in prop.children().filter(|n| n.is_element()) {
                    let name = (p.tag_name().namespace().unwrap_or(""), p.tag_name().name());
                    let text = || p.text().map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
                    let hrefs = || -> Vec<String> {
                        p.descendants()
                            .filter(|n| n.has_tag_name((DAV, "href")))
                            .filter_map(|n| n.text().map(|t| t.trim().to_string()))
                            .collect()
                    };
                    match name {
                        (DAV, "displayname") => r.displayname = text(),
                        (DAV, "getetag") => r.etag = text(),
                        (CS, "getctag") => r.ctag = text(),
                        (DAV, "sync-token") if r.ctag.is_none() => r.ctag = text(),
                        (APPLE, "calendar-color") => r.color = text(),
                        (CALDAV, "calendar-data") => r.calendar_data = p.text().map(str::to_string),
                        (DAV, "resourcetype") => {
                            r.resourcetypes = p.children().filter(|n| n.is_element()).map(|n| n.tag_name().name().to_string()).collect()
                        }
                        (DAV, "current-user-principal") => r.principal = hrefs().into_iter().next(),
                        (CALDAV, "calendar-home-set") => r.homes = hrefs(),
                        (CALDAV, "supported-calendar-component-set") => {
                            r.components = p
                                .children()
                                .filter(|n| n.has_tag_name((CALDAV, "comp")))
                                .filter_map(|n| n.attribute("name").map(|s| s.to_ascii_uppercase()))
                                .collect()
                        }
                        (DAV, "current-user-privilege-set") => {
                            r.privileges = Some(
                                p.descendants()
                                    .filter(|n| n.has_tag_name((DAV, "privilege")))
                                    .flat_map(|n| n.children().filter(|c| c.is_element()).map(|c| c.tag_name().name().to_string()))
                                    .collect(),
                            )
                        }
                        _ => {}
                    }
                }
            }
        }
        if !any_status && r.href.is_empty() {
            continue;
        }
        out.push(r);
    }
    Ok(out)
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// A resource path as stored: resolved against the collection, path only.
fn norm_href(base: &Url, href: &str) -> String {
    base.join(href).map(|u| u.path().to_string()).unwrap_or_else(|_| href.to_string())
}

/* ── Discovery ─────────────────────────────────────────────── */

#[derive(Debug, Clone)]
pub struct RemoteCalendar {
    pub url: Url,
    pub name: String,
    pub color: Option<String>,
    pub ctag: Option<String>,
    pub read_only: bool,
}

const CAL_PROPS: &str = "<d:resourcetype/><d:displayname/><cs:getctag/><d:sync-token/><ic:calendar-color/><c:supported-calendar-component-set/><d:current-user-privilege-set/>";

fn as_calendar(base: &Url, r: &DavResponse) -> Option<RemoteCalendar> {
    if !r.resourcetypes.iter().any(|t| t == "calendar") {
        return None;
    }
    if !r.components.is_empty() && !r.components.iter().any(|c| c == "VEVENT") {
        return None;
    }
    let url = base.join(&r.href).ok()?;
    let read_only = match &r.privileges {
        Some(p) => !p.iter().any(|x| matches!(x.as_str(), "write" | "write-content" | "all" | "bind")),
        None => false,
    };
    let fallback = url
        .path_segments()
        .and_then(|mut s| s.rfind(|x| !x.is_empty()).map(str::to_string))
        .unwrap_or_else(|| "Calendar".into());
    Some(RemoteCalendar {
        name: r.displayname.clone().filter(|n| !n.trim().is_empty()).unwrap_or(fallback),
        color: r.color.clone(),
        ctag: r.ctag.clone(),
        read_only,
        url,
    })
}

async fn discover(client: &Client, base: &Url) -> Result<Vec<RemoteCalendar>, String> {
    let probe = "<d:current-user-principal/><c:calendar-home-set/><d:resourcetype/><d:displayname/>";
    let mut start = base.clone();
    let first = match client.propfind(&start, "0", probe).await {
        Ok(r) => Some(r),
        Err(e) if e.contains("user name or password") => return Err(e),
        Err(_) => None,
    };
    let (mut at, mut responses) = match first {
        Some(r) => r,
        None => {
            start = base.join("/.well-known/caldav").map_err(|e| e.to_string())?;
            client.propfind(&start, "0", probe).await.map_err(|e| format!("no CalDAV service found at {base}: {e}"))?
        }
    };
    let mut me = responses.first().cloned().unwrap_or_default();
    // The URL is a calendar itself.
    if me.resourcetypes.iter().any(|t| t == "calendar") {
        let (u, rs) = client.propfind(&at, "0", CAL_PROPS).await?;
        return Ok(rs.iter().filter_map(|r| as_calendar(&u, r)).take(1).collect());
    }
    if me.homes.is_empty() && me.principal.is_none() && start == *base {
        // Some servers only answer the principal at the well-known URL.
        if let Ok(wk) = base.join("/.well-known/caldav") {
            if let Ok(r) = client.propfind(&wk, "0", probe).await {
                at = r.0;
                responses = r.1;
                me = responses.first().cloned().unwrap_or_default();
            }
        }
    }
    let mut homes: Vec<Url> = me.homes.iter().filter_map(|h| at.join(h).ok()).collect();
    if homes.is_empty() {
        if let Some(p) = &me.principal {
            let purl = at.join(p).map_err(|e| e.to_string())?;
            let (pu, rs) = client.propfind(&purl, "0", "<c:calendar-home-set/>").await?;
            homes = rs.iter().flat_map(|r| r.homes.iter().filter_map(|h| pu.join(h).ok()).collect::<Vec<_>>()).collect();
        }
    }
    if homes.is_empty() {
        // Last resort: the URL may list calendars directly.
        homes.push(at.clone());
    }
    let mut out: Vec<RemoteCalendar> = Vec::new();
    for home in homes {
        let (hu, rs) = client.propfind(&home, "1", CAL_PROPS).await?;
        for r in &rs {
            if let Some(c) = as_calendar(&hu, r) {
                if !out.iter().any(|o| o.url == c.url) {
                    out.push(c);
                }
            }
        }
    }
    if out.is_empty() {
        return Err("the server has no event calendars for this account".into());
    }
    Ok(out)
}

/* ── Sync ──────────────────────────────────────────────────── */

fn syncing() -> &'static Mutex<HashSet<String>> {
    static S: std::sync::OnceLock<Mutex<HashSet<String>>> = std::sync::OnceLock::new();
    S.get_or_init(|| Mutex::new(HashSet::new()))
}

pub fn is_syncing(account_id: &str) -> bool {
    syncing().lock().map(|s| s.contains(account_id)).unwrap_or(false)
}

struct SyncGuard(String);
impl Drop for SyncGuard {
    fn drop(&mut self) {
        if let Ok(mut s) = syncing().lock() {
            s.remove(&self.0);
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct SyncReport {
    pub calendars: usize,
    pub pushed: usize,
    pub pulled: usize,
    pub removed: usize,
    pub errors: Vec<String>,
}

impl SyncReport {
    pub fn to_json(&self) -> Json {
        json!({
            "calendars": self.calendars,
            "pushed": self.pushed,
            "pulled": self.pulled,
            "removed": self.removed,
            "errors": self.errors,
            "ok": self.errors.is_empty(),
        })
    }
}

fn now_text() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// Discover the account's calendars and sync each one. Errors are recorded
/// on the account (`last_error`) as well as returned.
pub async fn sync_account(db: &Db, uid: &str, account_id: &str) -> Result<SyncReport, AppError> {
    let acc = get_account(db, uid, account_id)?;
    {
        let mut s = syncing().lock().map_err(|_| AppError::Internal("sync lock".into()))?;
        if !s.insert(acc.id.clone()) {
            return Err(AppError::BadRequest("a sync of this account is already running".into()));
        }
    }
    let _guard = SyncGuard(acc.id.clone());
    let result = run_sync(db, &acc).await;
    let (last_error, report) = match result {
        Ok(r) => (r.errors.first().cloned().unwrap_or_default(), Ok(r)),
        Err(e) => (e.clone(), Err(AppError::BadRequest(e))),
    };
    db.execute(
        "UPDATE calendar_accounts SET last_sync = ?1, last_error = ?2 WHERE id = ?3",
        &[Value::text(now_text()), Value::text(last_error), Value::text(&acc.id)],
    )?;
    report
}

async fn run_sync(db: &Db, acc: &Account) -> Result<SyncReport, String> {
    let client = Client::new(acc)?;
    let base = normalize_url(&acc.url).map_err(|e| e.to_string())?;
    let remote = discover(&client, &base).await?;
    let uid = acc.user_id.as_str();
    let local: Vec<store::Calendar> = store::list_calendars(db, uid)
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|c| c.account_id == acc.id)
        .collect();
    let mut report = SyncReport::default();
    let mut keep: Vec<String> = Vec::new();
    let mut count = store::list_calendars(db, uid).map(|c| c.len()).unwrap_or(0);
    for rc in &remote {
        let url = rc.url.to_string();
        let cal_id = match local.iter().find(|c| c.remote_url == url) {
            Some(c) => {
                db.execute(
                    "UPDATE calendar_calendars SET read_only = ?1 WHERE id = ?2",
                    &[Value::Int(rc.read_only as i64), Value::text(&c.id)],
                )
                .map_err(|e| e.to_string())?;
                c.id.clone()
            }
            None => {
                let id = uuid::Uuid::new_v4().to_string();
                let color = rc
                    .color
                    .as_deref()
                    .and_then(|c| store::normalize_color(c).ok())
                    .unwrap_or_else(|| PALETTE[count % PALETTE.len()].to_string());
                count += 1;
                db.execute(
                    "INSERT INTO calendar_calendars (id, user_id, name, color, position, account_id, remote_url, read_only) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    &[
                        Value::text(&id),
                        Value::text(uid),
                        Value::text(rc.name.chars().take(100).collect::<String>()),
                        Value::text(color),
                        Value::Int(count as i64),
                        Value::text(&acc.id),
                        Value::text(&url),
                        Value::Int(rc.read_only as i64),
                    ],
                )
                .map_err(|e| e.to_string())?;
                id
            }
        };
        keep.push(cal_id.clone());
        let cal = store::get_calendar(db, uid, &cal_id).map_err(|e| e.to_string())?.ok_or("calendar vanished")?;
        report.calendars += 1;
        match sync_calendar(db, &client, &cal, rc).await {
            Ok((pushed, pulled, removed)) => {
                report.pushed += pushed;
                report.pulled += pulled;
                report.removed += removed;
            }
            Err(e) => report.errors.push(format!("{}: {e}", cal.name)),
        }
    }
    // Calendars the server no longer has go, with their events.
    for c in local.iter().filter(|c| !keep.contains(&c.id)) {
        let ids = crate::search::ids_where(db, "calendar_id = ?1", &[Value::text(&c.id)]);
        let _ = db.execute("DELETE FROM calendar_events WHERE calendar_id = ?1", &[Value::text(&c.id)]);
        crate::search::gone(uid, ids);
        let _ = db.execute("DELETE FROM calendar_tombstones WHERE calendar_id = ?1", &[Value::text(&c.id)]);
        let _ = db.execute("DELETE FROM calendar_calendars WHERE id = ?1", &[Value::text(&c.id)]);
    }
    let _ = store::ensure_default(db, uid);
    Ok(report)
}

fn etag_of(headers: &HeaderMap) -> String {
    headers.get("etag").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string()
}

fn resource_name(ical_uid: &str) -> String {
    let safe = !ical_uid.is_empty()
        && ical_uid.len() <= 120
        && ical_uid.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.');
    if safe {
        format!("{ical_uid}.ics")
    } else {
        format!("{}.ics", uuid::Uuid::new_v4())
    }
}

/// Sync one calendar: push deletions and changes, then pull. Returns
/// (pushed, pulled, removed).
async fn sync_calendar(db: &Db, client: &Client, cal: &store::Calendar, remote: &RemoteCalendar) -> Result<(usize, usize, usize), String> {
    let coll = remote.url.clone();
    let uid = cal.user_id.as_str();
    let mut pushed = 0;
    let err = |e: AppError| e.to_string();

    // 1. Deletions made here.
    for r in db
        .query("SELECT href, etag FROM calendar_tombstones WHERE calendar_id = ?1", &[Value::text(&cal.id)])
        .map_err(err)?
    {
        let (href, etag) = (as_text(&r[0]), as_text(&r[1]));
        let url = coll.join(&href).map_err(|e| e.to_string())?;
        let mut headers = Vec::new();
        if !etag.is_empty() {
            headers.push(("If-Match", etag.clone()));
        }
        let res = client.send("DELETE", &url, &headers, None).await?;
        let code = res.status.as_u16();
        if res.status.is_success() || matches!(code, 404 | 410 | 412) || cal.read_only {
            db.execute("DELETE FROM calendar_tombstones WHERE calendar_id = ?1 AND href = ?2", &[Value::text(&cal.id), Value::text(&href)])
                .map_err(err)?;
            pushed += res.status.is_success() as usize;
        } else {
            return Err(format!("could not delete an event on the server ({})", res.status));
        }
    }

    // 2. Local changes, one resource (UID) at a time.
    let dirty: Vec<String> = db
        .query("SELECT DISTINCT uid FROM calendar_events WHERE calendar_id = ?1 AND dirty = 1", &[Value::text(&cal.id)])
        .map_err(err)?
        .iter()
        .map(|r| as_text(&r[0]))
        .collect();
    let mut conflicts: HashSet<String> = HashSet::new();
    for ical_uid in dirty {
        let rows = store::resource_rows(db, &cal.id, &ical_uid).map_err(err)?;
        if rows.is_empty() {
            continue;
        }
        if cal.read_only {
            // Nothing can be written: the server copy comes back on pull.
            db.execute(
                "UPDATE calendar_events SET dirty = 0, etag = '' WHERE calendar_id = ?1 AND uid = ?2",
                &[Value::text(&cal.id), Value::text(&ical_uid)],
            )
            .map_err(err)?;
            continue;
        }
        let body = crate::ics::serialize(None, &rows);
        let existing_href = rows.iter().find(|r| !r.href.is_empty()).map(|r| (r.href.clone(), r.etag.clone()));
        let (href, condition) = match &existing_href {
            Some((h, e)) if !e.is_empty() => (h.clone(), ("If-Match", e.clone())),
            Some((h, _)) => (h.clone(), ("X-No-Condition", String::new())),
            None => (norm_href(&coll, &resource_name(&ical_uid)), ("If-None-Match", "*".to_string())),
        };
        let url = coll.join(&href).map_err(|e| e.to_string())?;
        let mut headers = vec![("Content-Type", "text/calendar; charset=utf-8".to_string())];
        if !condition.1.is_empty() {
            headers.push((condition.0, condition.1.clone()));
        }
        let mut res = client.send("PUT", &url, &headers, Some(body.clone())).await?;
        let mut final_href = href.clone();
        if res.status.as_u16() == 412 && existing_href.is_none() {
            // A resource with that name exists already: pick another.
            final_href = norm_href(&coll, &format!("{}.ics", uuid::Uuid::new_v4()));
            let url2 = coll.join(&final_href).map_err(|e| e.to_string())?;
            res = client.send("PUT", &url2, &headers, Some(body)).await?;
        }
        if res.status.is_success() {
            pushed += 1;
            // A row edited while the PUT was on its way stays dirty (its
            // sequence moved on) and goes out with the next sync.
            for r in &rows {
                db.execute(
                    "UPDATE calendar_events SET dirty = 0 WHERE id = ?1 AND sequence = ?2",
                    &[Value::text(&r.id), Value::Int(r.sequence)],
                )
                .map_err(err)?;
            }
            db.execute(
                "UPDATE calendar_events SET href = ?1, etag = ?2 WHERE calendar_id = ?3 AND uid = ?4",
                &[Value::text(&final_href), Value::text(etag_of(&res.headers)), Value::text(&cal.id), Value::text(&ical_uid)],
            )
            .map_err(err)?;
        } else if res.status.as_u16() == 412 {
            // Changed on the server too: the server wins, pulled below.
            conflicts.insert(final_href.clone());
            db.execute(
                "UPDATE calendar_events SET dirty = 0, etag = '' WHERE calendar_id = ?1 AND uid = ?2",
                &[Value::text(&cal.id), Value::text(&ical_uid)],
            )
            .map_err(err)?;
        } else if res.status.as_u16() == 403 {
            return Err("the server does not allow changes to this calendar".into());
        } else {
            return Err(format!("could not save an event on the server ({})", res.status));
        }
    }

    // 3. Pull, when the collection changed (or always, without a CTag).
    let unchanged = pushed == 0
        && conflicts.is_empty()
        && remote.ctag.as_deref().is_some_and(|t| !t.is_empty() && *t == cal.ctag);
    if unchanged {
        return Ok((pushed, 0, 0));
    }
    let (lu, listing) = client.propfind(&coll, "1", "<d:getetag/><d:resourcetype/>").await?;
    let coll_path = coll.path().to_string();
    let mut server: HashMap<String, String> = HashMap::new();
    for r in &listing {
        if r.resourcetypes.iter().any(|t| t == "collection") {
            continue;
        }
        let href = norm_href(&lu, &r.href);
        if href == coll_path || href.trim_end_matches('/') == coll_path.trim_end_matches('/') {
            continue;
        }
        server.insert(href, r.etag.clone().unwrap_or_default());
    }
    // What we hold per href (etag, dirty).
    let mut local: HashMap<String, (String, bool)> = HashMap::new();
    for r in db
        .query("SELECT href, etag, MAX(dirty) FROM calendar_events WHERE calendar_id = ?1 AND href != '' GROUP BY href", &[Value::text(&cal.id)])
        .map_err(err)?
    {
        local.insert(as_text(&r[0]), (as_text(&r[1]), as_int(&r[2]) != 0));
    }
    let mut removed = 0;
    let mut dropped: Vec<String> = Vec::new();
    for (href, (_, dirty)) in &local {
        if !server.contains_key(href) && !dirty {
            dropped.extend(crate::search::ids_where(
                db,
                "calendar_id = ?1 AND href = ?2",
                &[Value::text(&cal.id), Value::text(href)],
            ));
            removed += db
                .execute("DELETE FROM calendar_events WHERE calendar_id = ?1 AND href = ?2", &[Value::text(&cal.id), Value::text(href)])
                .map_err(err)?
                .min(1);
        }
    }
    crate::search::gone(uid, dropped);
    let wanted: Vec<String> = server
        .iter()
        .filter(|(href, etag)| match local.get(*href) {
            None => true,
            Some((_, true)) => false,
            Some((le, false)) => le.is_empty() || etag.is_empty() || le != *etag,
        })
        .map(|(h, _)| h.clone())
        .collect();
    let mut pulled = 0;
    for batch in wanted.chunks(MULTIGET_BATCH) {
        let hrefs: String = batch.iter().map(|h| format!("<d:href>{}</d:href>", xml_escape(h))).collect();
        let body = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<c:calendar-multiget xmlns:d=\"DAV:\" xmlns:c=\"{CALDAV}\"><d:prop><d:getetag/><c:calendar-data/></d:prop>{hrefs}</c:calendar-multiget>"
        );
        let mut got: Vec<(String, String, String)> = Vec::new();
        match client.report(&coll, body).await {
            Ok(rs) => {
                for r in rs {
                    if let Some(data) = r.calendar_data {
                        got.push((norm_href(&coll, &r.href), r.etag.unwrap_or_default(), data));
                    }
                }
            }
            Err(_) => {
                // No multiget: one GET per resource.
                for h in batch {
                    let url = coll.join(h).map_err(|e| e.to_string())?;
                    let res = client.send("GET", &url, &[], None).await?;
                    if res.status.is_success() {
                        got.push((h.clone(), etag_of(&res.headers), res.body));
                    }
                }
            }
        }
        for (href, etag, data) in got {
            let etag = if etag.is_empty() { server.get(&href).cloned().unwrap_or_default() } else { etag };
            let parsed = crate::ics::parse(&data);
            let rows = crate::ics::to_rows(uid, &cal.id, &parsed.events);
            // The resource's UIDs may have changed: drop what this href held.
            let stale: Vec<String> = db
                .query("SELECT DISTINCT uid FROM calendar_events WHERE calendar_id = ?1 AND href = ?2", &[Value::text(&cal.id), Value::text(&href)])
                .map_err(err)?
                .iter()
                .map(|r| as_text(&r[0]))
                .filter(|u| !rows.iter().any(|row| &row.uid == u))
                .collect();
            for u in stale {
                let ids = crate::search::ids_where(db, "calendar_id = ?1 AND uid = ?2", &[Value::text(&cal.id), Value::text(&u)]);
                crate::search::gone(uid, ids);
                db.execute("DELETE FROM calendar_events WHERE calendar_id = ?1 AND uid = ?2", &[Value::text(&cal.id), Value::text(&u)])
                    .map_err(err)?;
            }
            store::write_resources(db, uid, &cal.id, rows, &Origin::Remote { href: href.clone(), etag })
                .map_err(err)?;
            pulled += 1;
        }
    }
    let ctag = remote.ctag.clone().unwrap_or_default();
    db.execute("UPDATE calendar_calendars SET ctag = ?1 WHERE id = ?2", &[Value::text(ctag), Value::text(&cal.id)]).map_err(err)?;
    Ok((pushed, pulled, removed))
}

/// Accounts whose periodic sync is due (for the background loop).
pub fn due_accounts(db: &Db) -> Vec<(String, String)> {
    let now = chrono::Utc::now();
    all_accounts(db)
        .unwrap_or_default()
        .into_iter()
        .filter(|a| !is_syncing(&a.id))
        .filter(|a| {
            chrono::DateTime::parse_from_rfc3339(&a.last_sync)
                .map(|t| (now - t.with_timezone(&chrono::Utc)).num_minutes() >= a.sync_minutes.max(5))
                .unwrap_or(true)
        })
        .map(|a| (a.user_id, a.id))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multistatus_parsing() {
        let xml = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:cs="http://calendarserver.org/ns/" xmlns:ic="http://apple.com/ns/ical/">
 <d:response><d:href>/dav/cal/</d:href>
  <d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype><d:current-user-principal><d:href>/dav/principals/me/</d:href></d:current-user-principal></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>
 </d:response>
 <d:response><d:href>/dav/cal/work/</d:href>
  <d:propstat><d:prop><d:resourcetype><d:collection/><c:calendar/></d:resourcetype><d:displayname>Work</d:displayname>
   <cs:getctag>"42"</cs:getctag><ic:calendar-color>#FF0000FF</ic:calendar-color>
   <c:supported-calendar-component-set><c:comp name="VEVENT"/></c:supported-calendar-component-set>
   <d:current-user-privilege-set><d:privilege><d:read/></d:privilege></d:current-user-privilege-set></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat>
  <d:propstat><d:prop><d:getetag/></d:prop><d:status>HTTP/1.1 404 Not Found</d:status></d:propstat>
 </d:response>
 <d:response><d:href>/dav/cal/tasks/</d:href>
  <d:propstat><d:prop><d:resourcetype><d:collection/><c:calendar/></d:resourcetype>
   <c:supported-calendar-component-set><c:comp name="VTODO"/></c:supported-calendar-component-set></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>
 </d:response>
</d:multistatus>"#;
        let rs = parse_multistatus(xml).unwrap();
        assert_eq!(rs.len(), 3);
        assert_eq!(rs[0].principal.as_deref(), Some("/dav/principals/me/"));
        let base = Url::parse("https://example.org/dav/cal/").unwrap();
        let cals: Vec<RemoteCalendar> = rs.iter().filter_map(|r| as_calendar(&base, r)).collect();
        assert_eq!(cals.len(), 1);
        assert_eq!(cals[0].name, "Work");
        assert!(cals[0].read_only);
        assert_eq!(cals[0].ctag.as_deref(), Some("\"42\""));
        assert_eq!(store::normalize_color(cals[0].color.as_deref().unwrap()).unwrap(), "#ff0000");
        assert_eq!(cals[0].url.as_str(), "https://example.org/dav/cal/work/");
    }

    /* A small in-memory CalDAV server for the sync tests. */




    #[test]
    fn urls() {
        assert_eq!(normalize_url("dav.example.org/cal").unwrap().as_str(), "https://dav.example.org/cal/");
        assert!(normalize_url("ftp://x").is_err());
        let base = Url::parse("https://e.org/cal/work/").unwrap();
        assert_eq!(norm_href(&base, "/cal/work/a%20b.ics"), "/cal/work/a%20b.ics");
        assert_eq!(norm_href(&base, "x.ics"), "/cal/work/x.ics");
        assert_eq!(resource_name("abc-1"), "abc-1.ics");
        assert!(resource_name("a/b@c").ends_with(".ics"));
    }

    #[test]
    fn who_is_given_the_password() {
        let ok = |a: &str, b: &str| keeps_password(&Url::parse(a).unwrap(), &Url::parse(b).unwrap());
        assert!(ok("https://a.example/x", "https://a.example:443/y") && ok("http://a.example/", "https://a.example/"));
        assert!(!ok("https://a.example/", "http://a.example/") && !ok("https://a.example/", "https://a.example:8443/") && !ok("https://a.example/", "https://b.example/"));
    }
}
