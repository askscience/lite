//! CardDAV sync (RFC 6352): discover an address book from a server URL, then
//! two-way sync it with the local contacts that belong to the account.
//!
//! Sync order: local deletions (tombstones) are deleted on the server, local
//! changes (`dirty`) are uploaded with `If-Match`, then the server listing
//! (`PROPFIND` getetag) is compared with the local etags and what changed is
//! downloaded (`addressbook-multiget`, or one `GET` each when the server
//! refuses the report). Contacts that vanished from the server are removed
//! locally. On a conflict (`412`), the server's version wins.

use std::collections::{HashMap, HashSet};

use reqwest::{Method, StatusCode, Url};
use serde_json::{json, Value as Json};
use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::{as_opt_text, as_text};

use crate::{crypto, store, vcard};

/// A stored account (password decrypted).
#[derive(Debug, Clone)]
pub struct Account {
    pub id: String,
    pub label: String,
    pub url: String,
    pub username: String,
    pub password: String,
    pub addressbook_url: String,
    pub last_sync: String,
    pub last_error: String,
}

impl Account {
    pub fn to_json(&self, db: &Db, user: &str) -> Json {
        let count = db.query(
            "SELECT COUNT(*) FROM contacts_contacts WHERE user_id = ?1 AND account_id = ?2",
            &[Value::text(user), Value::text(&self.id)],
        ).ok().and_then(|r| r.first().map(|r| lite_compat::util::as_int(&r[0]))).unwrap_or(0);
        json!({
            "account_id": self.id,
            "label": self.label,
            "url": self.url,
            "username": self.username,
            "addressbook_url": self.addressbook_url,
            "last_sync": self.last_sync,
            "last_error": self.last_error,
            "contacts": count,
        })
    }
}

const ACCOUNT_COLS: &str = "id, label, url, username, password, addressbook_url, last_sync, last_error";

fn row_account(r: &[Value]) -> Result<Account, AppError> {
    Ok(Account {
        id: as_text(&r[0]),
        label: as_text(&r[1]),
        url: as_text(&r[2]),
        username: as_text(&r[3]),
        password: crypto::decrypt(&as_text(&r[4]))?,
        addressbook_url: as_text(&r[5]),
        last_sync: as_text(&r[6]),
        last_error: as_text(&r[7]),
    })
}

pub fn accounts(db: &Db, user: &str) -> Result<Vec<Account>, AppError> {
    let rows = db.query(
        &format!("SELECT {ACCOUNT_COLS} FROM contacts_accounts WHERE user_id = ?1 ORDER BY created_at"),
        &[Value::text(user)],
    )?;
    rows.iter().map(|r| row_account(r)).collect()
}

pub fn account(db: &Db, user: &str, id: &str) -> Result<Account, AppError> {
    let rows = db.query(
        &format!("SELECT {ACCOUNT_COLS} FROM contacts_accounts WHERE user_id = ?1 AND (id = ?2 OR lower(label) = lower(?2))"),
        &[Value::text(user), Value::text(id)],
    )?;
    rows.first().map(|r| row_account(r)).transpose()?.ok_or_else(|| AppError::NotFound("Account not found".into()))
}

pub fn save_account(db: &Db, user: &str, a: &Account) -> Result<(), AppError> {
    let enc = crypto::encrypt(&a.password)?;
    db.execute(
        "INSERT INTO contacts_accounts (id, user_id, label, url, username, password, addressbook_url) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT(id) DO UPDATE SET label = excluded.label, \
         url = excluded.url, username = excluded.username, password = excluded.password, \
         addressbook_url = excluded.addressbook_url",
        &[Value::text(&a.id), Value::text(user), Value::text(&a.label), Value::text(&a.url),
          Value::text(&a.username), Value::text(enc), Value::text(&a.addressbook_url)],
    )?;
    Ok(())
}

/// Remove an account. Its contacts stay on this device (`keep_contacts`) or
/// are deleted with it; nothing is deleted on the server.
pub fn delete_account(db: &Db, user: &str, id: &str, keep_contacts: bool) -> Result<(), AppError> {
    if keep_contacts {
        db.execute(
            "UPDATE contacts_contacts SET account_id = NULL, remote_href = NULL, remote_etag = NULL, dirty = 0 \
             WHERE user_id = ?1 AND account_id = ?2",
            &[Value::text(user), Value::text(id)],
        )?;
    } else {
        let ids: Vec<String> = db
            .query("SELECT id FROM contacts_contacts WHERE user_id = ?1 AND account_id = ?2", &[Value::text(user), Value::text(id)])?
            .iter()
            .map(|r| as_text(&r[0]))
            .collect();
        db.execute("DELETE FROM contacts_contacts WHERE user_id = ?1 AND account_id = ?2", &[Value::text(user), Value::text(id)])?;
        crate::search::gone(user, ids);
    }
    db.execute("DELETE FROM contacts_tombstones WHERE user_id = ?1 AND account_id = ?2", &[Value::text(user), Value::text(id)])?;
    let n = db.execute("DELETE FROM contacts_accounts WHERE user_id = ?1 AND id = ?2", &[Value::text(user), Value::text(id)])?;
    if n == 0 { return Err(AppError::NotFound("Account not found".into())); }
    Ok(())
}

/* ── HTTP / WebDAV ────────────────────────────────────────────── */

pub struct Client {
    http: reqwest::Client,
    username: String,
    password: String,
}

/// One `<response>` of a multistatus.
#[derive(Debug, Default, Clone)]
pub struct Entry {
    pub href: String,
    pub etag: Option<String>,
    pub address_data: Option<String>,
    pub is_addressbook: bool,
    pub is_collection: bool,
    pub principal: Option<String>,
    pub home: Option<String>,
    pub displayname: Option<String>,
}

const DAV: &str = "DAV:";
const CARD: &str = "urn:ietf:params:xml:ns:carddav";

/// Parse a WebDAV multistatus body.
pub fn parse_multistatus(xml: &str) -> Result<Vec<Entry>, AppError> {
    let doc = roxmltree::Document::parse(xml).map_err(|e| AppError::Internal(format!("CardDAV: bad XML: {e}")))?;
    let is = |n: &roxmltree::Node, ns: &str, name: &str| n.is_element() && n.tag_name().name() == name && n.tag_name().namespace() == Some(ns);
    let mut out = Vec::new();
    for resp in doc.descendants().filter(|n| is(n, DAV, "response")) {
        let mut e = Entry::default();
        if let Some(h) = resp.children().find(|n| is(n, DAV, "href")) {
            e.href = h.text().unwrap_or("").trim().to_string();
        }
        for ps in resp.children().filter(|n| is(n, DAV, "propstat")) {
            let ok = ps.children().find(|n| is(n, DAV, "status"))
                .and_then(|s| s.text()).map(|s| s.contains(" 200")).unwrap_or(true);
            if !ok { continue; }
            let Some(prop) = ps.children().find(|n| is(n, DAV, "prop")) else { continue };
            for p in prop.children().filter(|n| n.is_element()) {
                let href_child = || p.descendants().find(|n| is(n, DAV, "href")).and_then(|h| h.text()).map(|t| t.trim().to_string());
                match (p.tag_name().namespace(), p.tag_name().name()) {
                    (Some(DAV), "getetag") => e.etag = p.text().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()),
                    (Some(DAV), "displayname") => e.displayname = p.text().map(|t| t.trim().to_string()),
                    (Some(DAV), "resourcetype") => {
                        e.is_collection = p.children().any(|n| is(&n, DAV, "collection"));
                        e.is_addressbook = p.children().any(|n| is(&n, CARD, "addressbook"));
                    }
                    (Some(DAV), "current-user-principal") => e.principal = href_child(),
                    (Some(CARD), "addressbook-home-set") => e.home = href_child(),
                    (Some(CARD), "address-data") => e.address_data = p.text().map(str::to_string),
                    _ => {}
                }
            }
        }
        out.push(e);
    }
    Ok(out)
}

/// Strip quotes and the weak marker so etags compare across servers.
fn etag_norm(e: &str) -> String {
    e.trim().trim_start_matches("W/").trim_matches('"').to_string()
}

fn same_path(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

/// Whether a redirect from `from` to `to` may be given the password: the same server,
/// or an encrypted one of the same site (iCloud has one per user), or the one that
/// `/.well-known/` names, which is there to say where the address book is.
fn keeps_password(from: &Url, to: &Url) -> bool {
    if (from.scheme(), from.host_str(), from.port_or_known_default()) == (to.scheme(), to.host_str(), to.port_or_known_default()) {
        return true;
    }
    if to.scheme() != "https" {
        return false;
    }
    let site = |u: &Url| -> Option<String> {
        let h = u.host_str()?.to_ascii_lowercase();
        if h.starts_with('[') || h.parse::<std::net::Ipv4Addr>().is_ok() {
            return Some(h);
        }
        let parts: Vec<&str> = h.split('.').collect();
        // Three for names like example.co.uk.
        let n = if parts.len() >= 3 && parts[parts.len() - 2].len() <= 3 { 3 } else { 2 };
        Some(parts[parts.len().saturating_sub(n)..].join("."))
    };
    from.path().starts_with("/.well-known/") || site(from) == site(to)
}

impl Client {
    pub fn new(username: &str, password: &str) -> Result<Self, AppError> {
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("LiteAura-Contacts/1")
            .build()
            .map_err(|e| AppError::Internal(format!("http client: {e}")))?;
        Ok(Self { http, username: username.into(), password: password.into() })
    }

    /// One request, following redirects with the same method (WebDAV
    /// servers redirect `PROPFIND` from `/.well-known/carddav`).
    async fn send(&self, method: &str, url: &str, depth: Option<&str>, body: Option<&str>, extra: &[(&str, String)])
        -> Result<(StatusCode, reqwest::header::HeaderMap, String, Url), AppError>
    {
        let mut url = Url::parse(url).map_err(|_| AppError::BadRequest(format!("invalid URL: {url}")))?;
        let m = Method::from_bytes(method.as_bytes()).map_err(|_| AppError::Internal("bad method".into()))?;
        let mut keeps = true;
        for _ in 0..6 {
            let mut req = self.http.request(m.clone(), url.clone());
            if keeps && (!self.username.is_empty() || !self.password.is_empty()) {
                req = req.basic_auth(&self.username, Some(&self.password));
            }
            if let Some(d) = depth { req = req.header("Depth", d); }
            for (k, v) in extra { req = req.header(*k, v.as_str()); }
            if let Some(b) = body {
                let ct = if method == "PUT" { "text/vcard; charset=utf-8" } else { "application/xml; charset=utf-8" };
                req = req.header("Content-Type", ct).body(b.to_string());
            }
            let resp = req.send().await.map_err(|e| AppError::Internal(format!("CardDAV: {e}")))?;
            let status = resp.status();
            if status.is_redirection() {
                if let Some(loc) = resp.headers().get("location").and_then(|v| v.to_str().ok()) {
                    let to = url.join(loc).map_err(|_| AppError::Internal("CardDAV: bad redirect".into()))?;
                    if url.scheme() == "https" && to.scheme() != "https" {
                        return Err(AppError::BadRequest("CardDAV: the server leads to an address that is not encrypted".into()));
                    }
                    keeps &= keeps_password(&url, &to);
                    url = to;
                    continue;
                }
            }
            if status == StatusCode::UNAUTHORIZED {
                return Err(AppError::BadRequest("CardDAV: the server refused the user name or password".into()));
            }
            let headers = resp.headers().clone();
            let text = resp.text().await.unwrap_or_default();
            return Ok((status, headers, text, url));
        }
        Err(AppError::Internal("CardDAV: too many redirects".into()))
    }

    async fn propfind(&self, url: &str, depth: &str, props: &str) -> Result<(Vec<Entry>, Url), AppError> {
        let body = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?><d:propfind xmlns:d=\"DAV:\" xmlns:card=\"{CARD}\"><d:prop>{props}</d:prop></d:propfind>"
        );
        let (status, _, text, final_url) = self.send("PROPFIND", url, Some(depth), Some(&body), &[]).await?;
        if status.as_u16() != 207 {
            return Err(AppError::BadRequest(format!("CardDAV: PROPFIND {url} answered {status}")));
        }
        Ok((parse_multistatus(&text)?, final_url))
    }

    /// Find the address book behind a URL: the URL itself, its user's
    /// address-book home, or the server's `/.well-known/carddav`.
    pub async fn discover(&self, url: &str) -> Result<String, AppError> {
        let props = "<d:resourcetype/><d:current-user-principal/><card:addressbook-home-set/>";
        let first = self.propfind(url, "0", props).await;
        let (entries, base) = match first {
            Ok(r) => r,
            Err(_) => {
                let u = Url::parse(url).map_err(|_| AppError::BadRequest(format!("invalid URL: {url}")))?;
                let wk = u.join("/.well-known/carddav").map_err(|_| AppError::BadRequest("invalid URL".into()))?;
                self.propfind(wk.as_str(), "0", props).await?
            }
        };
        let me = entries.first().cloned().unwrap_or_default();
        if me.is_addressbook {
            return Ok(base.to_string());
        }
        let home = match me.home {
            Some(h) => base.join(&h).map_err(|_| AppError::Internal("bad home".into()))?,
            None => {
                let principal = me.principal.ok_or_else(|| AppError::BadRequest("CardDAV: no address book found at this URL".into()))?;
                let purl = base.join(&principal).map_err(|_| AppError::Internal("bad principal".into()))?;
                let (pe, pbase) = self.propfind(purl.as_str(), "0", "<card:addressbook-home-set/>").await?;
                let h = pe.first().and_then(|e| e.home.clone())
                    .ok_or_else(|| AppError::BadRequest("CardDAV: the server has no address-book home".into()))?;
                pbase.join(&h).map_err(|_| AppError::Internal("bad home".into()))?
            }
        };
        let (books, hbase) = self.propfind(home.as_str(), "1", "<d:resourcetype/><d:displayname/>").await?;
        let book = books.iter().find(|e| e.is_addressbook)
            .ok_or_else(|| AppError::BadRequest("CardDAV: no address book in the account".into()))?;
        Ok(hbase.join(&book.href).map_err(|_| AppError::Internal("bad address book".into()))?.to_string())
    }

    /// (href, etag) of every card in the address book.
    async fn list_cards(&self, book: &str) -> Result<(Vec<(String, String)>, Url), AppError> {
        let (entries, base) = self.propfind(book, "1", "<d:getetag/><d:resourcetype/>").await?;
        let book_path = base.path().to_string();
        Ok((entries.into_iter()
            .filter(|e| !e.is_collection && !same_path(&e.href, &book_path) && !e.href.is_empty())
            .map(|e| (e.href, e.etag.map(|t| etag_norm(&t)).unwrap_or_default()))
            .collect(), base))
    }

    /// Download cards: `addressbook-multiget` in batches, `GET` as fallback.
    async fn fetch_cards(&self, base: &Url, hrefs: &[String]) -> Result<Vec<(String, String, String)>, AppError> {
        let mut out = Vec::new();
        for chunk in hrefs.chunks(50) {
            let body = format!(
                "<?xml version=\"1.0\" encoding=\"utf-8\"?><card:addressbook-multiget xmlns:d=\"DAV:\" xmlns:card=\"{CARD}\">\
                 <d:prop><d:getetag/><card:address-data/></d:prop>{}</card:addressbook-multiget>",
                chunk.iter().map(|h| format!("<d:href>{}</d:href>", xml_escape(h))).collect::<String>()
            );
            let (status, _, text, _) = self.send("REPORT", base.as_str(), Some("1"), Some(&body), &[]).await?;
            let mut got = HashSet::new();
            if status.as_u16() == 207 {
                for e in parse_multistatus(&text)? {
                    if let Some(data) = e.address_data {
                        got.insert(e.href.clone());
                        out.push((e.href, e.etag.map(|t| etag_norm(&t)).unwrap_or_default(), data));
                    }
                }
            }
            for h in chunk.iter().filter(|h| !got.contains(*h) && !got.iter().any(|g| same_path(g, h))) {
                let url = base.join(h).map_err(|_| AppError::Internal("bad href".into()))?;
                let (st, headers, text, _) = self.send("GET", url.as_str(), None, None, &[]).await?;
                if st.is_success() {
                    let etag = headers.get("etag").and_then(|v| v.to_str().ok()).map(etag_norm).unwrap_or_default();
                    out.push((h.clone(), etag, text));
                }
            }
        }
        Ok(out)
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// What a sync did.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Report {
    pub uploaded: usize,
    pub downloaded: usize,
    pub deleted_remote: usize,
    pub deleted_local: usize,
    pub conflicts: usize,
}

impl Report {
    pub fn to_json(&self) -> Json {
        json!({
            "uploaded": self.uploaded, "downloaded": self.downloaded,
            "deleted_remote": self.deleted_remote, "deleted_local": self.deleted_local,
            "conflicts": self.conflicts,
        })
    }
}

fn set_remote(db: &Db, id: &str, href: &str, etag: &str) -> Result<(), AppError> {
    db.execute(
        "UPDATE contacts_contacts SET remote_href = ?1, remote_etag = ?2, dirty = 0 WHERE id = ?3",
        &[Value::text(href), Value::text(etag), Value::text(id)],
    )?;
    Ok(())
}

/// What a sync changed locally, for the desktop search (sent in one batch
/// when the sync ends, even on an error).
#[derive(Default)]
struct Touched {
    written: Vec<String>,
    deleted: Vec<String>,
}

impl Touched {
    fn flush(self, db: &Db, user: &str) {
        let mut contacts = Vec::with_capacity(self.written.len());
        for id in &self.written {
            if let Ok(Some(c)) = store::get(db, user, id) {
                contacts.push(c);
            }
        }
        crate::search::changed_many(user, &contacts);
        crate::search::gone(user, self.deleted);
    }
}

/// Write a downloaded card over the local contact `id` (or a new one).
/// Returns the local contact's id.
fn store_card(db: &Db, user: &str, acc: &Account, existing: Option<&str>, href: &str, etag: &str, data: &str) -> Result<Option<String>, AppError> {
    let Some(card) = vcard::parse(data).into_iter().next() else { return Ok(None) };
    let mut c = card.contact;
    c.account_id = Some(acc.id.clone());
    match existing {
        Some(id) => {
            let cur = store::require(db, user, id)?;
            c.id = cur.id;
            if c.uid.is_empty() { c.uid = cur.uid; }
            store::update_quiet(db, user, &c, false)?;
        }
        None => {
            store::insert_quiet(db, user, &mut c)?;
        }
    }
    let photo = card.photo.and_then(|b| crate::photo::normalize(&b).ok());
    store::set_photo_quiet(db, user, &c.id, photo)?;
    set_remote(db, &c.id, href, etag)?;
    Ok(Some(c.id))
}

/// Two-way sync of one account.
pub async fn sync(db: &Db, user: &str, acc: &Account) -> Result<Report, AppError> {
    let mut touched = Touched::default();
    let result = sync_inner(db, user, acc, &mut touched).await;
    touched.flush(db, user);
    let (err, ok) = match &result { Ok(_) => (String::new(), true), Err(e) => (e.to_string(), false) };
    db.execute(
        "UPDATE contacts_accounts SET last_error = ?1, last_sync = CASE WHEN ?2 = 1 THEN datetime('now') ELSE last_sync END WHERE id = ?3",
        &[Value::text(err), Value::Int(ok as i64), Value::text(&acc.id)],
    )?;
    result
}

async fn sync_inner(db: &Db, user: &str, acc: &Account, touched: &mut Touched) -> Result<Report, AppError> {
    let client = Client::new(&acc.username, &acc.password)?;
    let book = if acc.addressbook_url.is_empty() { client.discover(&acc.url).await? } else { acc.addressbook_url.clone() };
    let base = Url::parse(&book).map_err(|_| AppError::BadRequest("invalid address book URL".into()))?;
    let mut report = Report::default();

    // 1. Local deletions.
    let tombs = db.query(
        "SELECT href, etag FROM contacts_tombstones WHERE account_id = ?1 AND user_id = ?2",
        &[Value::text(&acc.id), Value::text(user)],
    )?;
    for t in tombs {
        let (href, etag) = (as_text(&t[0]), as_text(&t[1]));
        let url = base.join(&href).map_err(|_| AppError::Internal("bad href".into()))?;
        let mut extra = Vec::new();
        if !etag.is_empty() { extra.push(("If-Match", format!("\"{etag}\""))); }
        let (st, _, _, _) = client.send("DELETE", url.as_str(), None, None, &extra).await?;
        if st.is_success() { report.deleted_remote += 1; }
        if st.is_success() || st == StatusCode::NOT_FOUND || st == StatusCode::PRECONDITION_FAILED {
            db.execute("DELETE FROM contacts_tombstones WHERE account_id = ?1 AND href = ?2", &[Value::text(&acc.id), Value::text(&href)])?;
        }
    }

    // 2. Local changes.
    let dirty = db.query(
        "SELECT id, remote_href, remote_etag FROM contacts_contacts WHERE user_id = ?1 AND account_id = ?2 AND dirty = 1",
        &[Value::text(user), Value::text(&acc.id)],
    )?;
    for d in dirty {
        let id = as_text(&d[0]);
        let href = as_opt_text(&d[1]).filter(|s| !s.is_empty());
        let etag = as_text(&d[2]);
        let c = store::require(db, user, &id)?;
        let photo = store::get_photo(db, user, &id)?;
        let body = vcard::write(&c, photo.as_deref(), vcard::Version::V3);
        let (target, extra) = match &href {
            Some(h) => (base.join(h).map_err(|_| AppError::Internal("bad href".into()))?,
                if etag.is_empty() { vec![] } else { vec![("If-Match", format!("\"{etag}\""))] }),
            None => {
                let name: String = c.uid.trim_start_matches("urn:uuid:").chars()
                    .map(|ch| if ch.is_ascii_alphanumeric() || ch == '-' { ch } else { '_' }).collect();
                (base.join(&format!("{name}.vcf")).map_err(|_| AppError::Internal("bad href".into()))?,
                    vec![("If-None-Match", "*".to_string())])
            }
        };
        let (st, headers, _, _) = client.send("PUT", target.as_str(), None, Some(&body), &extra).await?;
        if st.is_success() {
            let new_etag = headers.get("etag").and_then(|v| v.to_str().ok()).map(etag_norm).unwrap_or_default();
            set_remote(db, &id, target.path(), &new_etag)?;
            report.uploaded += 1;
        } else if st == StatusCode::PRECONDITION_FAILED {
            // Changed on the server meanwhile: its version wins below.
            db.execute("UPDATE contacts_contacts SET dirty = 0, remote_etag = '' WHERE id = ?1", &[Value::text(&id)])?;
            report.conflicts += 1;
        } else {
            return Err(AppError::BadRequest(format!("CardDAV: upload answered {st}")));
        }
    }

    // 3. Server changes.
    let (remote, list_base) = client.list_cards(&book).await?;
    let local = db.query(
        "SELECT id, remote_href, remote_etag, dirty FROM contacts_contacts WHERE user_id = ?1 AND account_id = ?2 AND remote_href IS NOT NULL",
        &[Value::text(user), Value::text(&acc.id)],
    )?;
    let path_of = |h: &str| list_base.join(h).map(|u| u.path().to_string()).unwrap_or_else(|_| h.to_string());
    let mut by_href: HashMap<String, (String, String)> = HashMap::new();
    for r in &local {
        by_href.insert(path_of(&as_text(&r[1])), (as_text(&r[0]), etag_norm(&as_text(&r[2]))));
    }
    let mut want: Vec<String> = Vec::new();
    let mut remote_paths = HashSet::new();
    for (href, etag) in &remote {
        let p = path_of(href);
        remote_paths.insert(p.clone());
        match by_href.get(&p) {
            Some((_, local_etag)) if !etag.is_empty() && local_etag == etag => {}
            _ => want.push(href.clone()),
        }
    }
    for (href, etag, data) in client.fetch_cards(&list_base, &want).await? {
        let p = path_of(&href);
        let existing = by_href.get(&p).map(|(id, _)| id.clone()).or_else(|| {
            // A card we have not linked yet but know by UID (an earlier
            // upload whose response carried no ETag, or a re-added account).
            vcard::parse(&data).first().and_then(|c| store::find_by_uid(db, user, &c.contact.uid).ok().flatten())
                .filter(|c| c.account_id.as_deref() == Some(acc.id.as_str()))
                .map(|c| c.id)
        });
        touched.written.extend(store_card(db, user, acc, existing.as_deref(), &p, &etag, &data)?);
        report.downloaded += 1;
    }

    // 4. Gone from the server.
    for r in &local {
        let p = path_of(&as_text(&r[1]));
        if !remote_paths.contains(&p) && lite_compat::util::as_int(&r[3]) == 0 {
            db.execute("DELETE FROM contacts_contacts WHERE id = ?1 AND user_id = ?2", &[Value::text(as_text(&r[0])), Value::text(user)])?;
            touched.deleted.push(as_text(&r[0]));
            report.deleted_local += 1;
        }
    }

    if acc.addressbook_url != book {
        db.execute("UPDATE contacts_accounts SET addressbook_url = ?1 WHERE id = ?2", &[Value::text(&book), Value::text(&acc.id)])?;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn parses_multistatus() {
        let xml = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:card="urn:ietf:params:xml:ns:carddav">
 <d:response><d:href>/dav/books/main/</d:href>
  <d:propstat><d:prop><d:resourcetype><d:collection/><card:addressbook/></d:resourcetype>
   <d:current-user-principal><d:href>/principals/u/</d:href></d:current-user-principal></d:prop>
   <d:status>HTTP/1.1 200 OK</d:status></d:propstat>
  <d:propstat><d:prop><card:addressbook-home-set/></d:prop><d:status>HTTP/1.1 404 Not Found</d:status></d:propstat>
 </d:response>
 <d:response><d:href>/dav/books/main/a.vcf</d:href>
  <d:propstat><d:prop><d:getetag>"abc"</d:getetag><card:address-data>BEGIN:VCARD
END:VCARD</card:address-data></d:prop></d:propstat></d:response>
</d:multistatus>"#;
        let e = parse_multistatus(xml).unwrap();
        assert_eq!(e.len(), 2);
        assert!(e[0].is_addressbook && e[0].is_collection);
        assert_eq!(e[0].principal.as_deref(), Some("/principals/u/"));
        assert_eq!(e[0].home, None);
        assert_eq!(e[1].etag.as_deref(), Some("\"abc\""));
        assert!(e[1].address_data.as_deref().unwrap().starts_with("BEGIN:VCARD"));
        assert_eq!(etag_norm("W/\"abc\""), "abc");
    }

    /* A tiny in-memory CardDAV server on 127.0.0.1 for the end-to-end sync
       test: plain std, one thread per connection, keep-alive. */

    type Cards = Arc<Mutex<HashMap<String, (u32, String)>>>;

    struct Reply {
        status: u16,
        headers: Vec<(String, String)>,
        body: String,
    }

    fn reply(status: u16, body: &str) -> Reply {
        Reply { status, headers: Vec::new(), body: body.to_string() }
    }

    fn ms(body: &str) -> Reply {
        Reply {
            status: 207,
            headers: vec![("Content-Type".into(), "application/xml".into())],
            body: format!("<?xml version=\"1.0\"?><d:multistatus xmlns:d=\"DAV:\" xmlns:card=\"urn:ietf:params:xml:ns:carddav\">{body}</d:multistatus>"),
        }
    }

    fn dav(cards: &Cards, method: &str, path: &str, headers: &HashMap<String, String>, body: &str) -> Reply {
        let h = |k: &str| headers.get(k).cloned().unwrap_or_default();
        if h("authorization") != format!("Basic {}", base64::Engine::encode(&base64::engine::general_purpose::STANDARD, "u:p")) {
            return reply(401, "");
        }
        let depth = if h("depth").is_empty() { "0".to_string() } else { h("depth") };
        let if_match = headers.get("if-match").map(|s| s.trim_matches('"').to_string());
        let ok = |p: &str| format!("<d:propstat><d:prop>{p}</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>");
        match (method, path) {
            ("PROPFIND", "/") => reply(404, ""),
            ("PROPFIND", "/.well-known/carddav") => Reply { status: 301, headers: vec![("Location".into(), "/dav/".into())], body: String::new() },
            ("PROPFIND", "/dav/") => ms(&format!("<d:response><d:href>/dav/</d:href>{}</d:response>",
                ok("<d:resourcetype><d:collection/></d:resourcetype><d:current-user-principal><d:href>/principals/u/</d:href></d:current-user-principal>"))),
            ("PROPFIND", "/principals/u/") => ms(&format!("<d:response><d:href>/principals/u/</d:href>{}</d:response>",
                ok("<card:addressbook-home-set><d:href>/dav/books/</d:href></card:addressbook-home-set>"))),
            ("PROPFIND", "/dav/books/") => ms(&format!(
                "<d:response><d:href>/dav/books/</d:href>{}</d:response><d:response><d:href>/dav/books/main/</d:href>{}</d:response>",
                ok("<d:resourcetype><d:collection/></d:resourcetype>"),
                ok("<d:resourcetype><d:collection/><card:addressbook/></d:resourcetype>"))),
            ("PROPFIND", "/dav/books/main/") => {
                let mut out = format!("<d:response><d:href>/dav/books/main/</d:href>{}</d:response>",
                    ok("<d:resourcetype><d:collection/><card:addressbook/></d:resourcetype>"));
                if depth == "1" {
                    for (href, (etag, _)) in cards.lock().unwrap().iter() {
                        out.push_str(&format!("<d:response><d:href>{href}</d:href>{}</d:response>",
                            ok(&format!("<d:getetag>\"{etag}\"</d:getetag><d:resourcetype/>"))));
                    }
                }
                ms(&out)
            }
            ("REPORT", "/dav/books/main/") => {
                let cards = cards.lock().unwrap();
                let mut out = String::new();
                for part in body.split("<d:href>").skip(1) {
                    let href = part.split("</d:href>").next().unwrap();
                    if let Some((etag, data)) = cards.get(href) {
                        out.push_str(&format!("<d:response><d:href>{href}</d:href>{}</d:response>",
                            ok(&format!("<d:getetag>\"{etag}\"</d:getetag><card:address-data>{}</card:address-data>", xml_escape(data)))));
                    }
                }
                ms(&out)
            }
            ("PUT", p) => {
                let mut cards = cards.lock().unwrap();
                if let (Some(want), Some((etag, _))) = (&if_match, cards.get(p)) {
                    if *want != etag.to_string() {
                        return reply(412, "");
                    }
                }
                let etag = cards.get(p).map(|(e, _)| e + 1).unwrap_or(1);
                cards.insert(p.to_string(), (etag, body.to_string()));
                Reply { status: 201, headers: vec![("ETag".into(), format!("\"{etag}\""))], body: String::new() }
            }
            ("DELETE", p) => {
                if cards.lock().unwrap().remove(p).is_some() { reply(204, "") } else { reply(404, "") }
            }
            _ => reply(405, ""),
        }
    }

    /// Serves one connection: requests one after another until it closes.
    fn serve(stream: std::net::TcpStream, cards: Cards) {
        use std::io::{BufRead, BufReader, Read, Write};
        let mut out = stream.try_clone().unwrap();
        let mut r = BufReader::new(stream);
        loop {
            let mut line = String::new();
            if r.read_line(&mut line).unwrap_or(0) == 0 {
                return;
            }
            let mut parts = line.split_whitespace();
            let (method, target) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("/").to_string());
            let path = target.split('?').next().unwrap_or("/").to_string();
            let mut headers = HashMap::new();
            loop {
                let mut h = String::new();
                if r.read_line(&mut h).unwrap_or(0) == 0 {
                    return;
                }
                let h = h.trim_end();
                if h.is_empty() {
                    break;
                }
                if let Some((k, v)) = h.split_once(':') {
                    headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
                }
            }
            let len: usize = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
            let mut body = vec![0u8; len];
            if r.read_exact(&mut body).is_err() {
                return;
            }
            let rep = dav(&cards, &method, &path, &headers, &String::from_utf8_lossy(&body));
            let mut head = format!("HTTP/1.1 {} X\r\nContent-Length: {}\r\n", rep.status, rep.body.len());
            for (k, v) in &rep.headers {
                head.push_str(&format!("{k}: {v}\r\n"));
            }
            head.push_str("\r\n");
            if out.write_all(head.as_bytes()).and_then(|_| out.write_all(rep.body.as_bytes())).is_err() {
                return;
            }
        }
    }

    #[test]
    fn end_to_end_sync_with_a_fake_server() {
        let cards: Cards = Arc::new(Mutex::new(HashMap::new()));
        cards.lock().unwrap().insert("/dav/books/main/remote1.vcf".into(),
            (7, "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Remote Person\r\nN:Person;Remote;;;\r\nEMAIL:r@x.it\r\nUID:r1\r\nEND:VCARD\r\n".into()));
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let state = cards.clone();
        std::thread::spawn(move || {
            for s in listener.incoming().flatten() {
                let c = state.clone();
                std::thread::spawn(move || serve(s, c));
            }
        });
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            crate::crypto::use_test_key();
            let db = store::testdb::open("carddav");
            let client = Client::new("u", "p").unwrap();
            let book = client.discover(&format!("http://{addr}/")).await.unwrap();
            assert_eq!(book, format!("http://{addr}/dav/books/main/"));
            assert!(Client::new("u", "wrong").unwrap().discover(&book).await.is_err());

            let acc = Account { id: "acc".into(), label: "Test".into(), url: format!("http://{addr}/"), username: "u".into(),
                password: "p".into(), addressbook_url: String::new(), last_sync: String::new(), last_error: String::new() };
            save_account(&db, "u1", &acc).unwrap();
            assert_eq!(account(&db, "u1", "acc").unwrap().password, "p");

            // A local contact in the account is uploaded; the remote one comes down.
            let mut local = crate::model::Contact {
                given_name: "Local".into(), family_name: "Person".into(), account_id: Some("acc".into()),
                ..Default::default()
            };
            store::insert(&db, "u1", &mut local).unwrap();
            let r = sync(&db, "u1", &acc).await.unwrap();
            assert_eq!((r.uploaded, r.downloaded), (1, 1));
            assert_eq!(cards.lock().unwrap().len(), 2);
            let all = store::list(&db, "u1").unwrap();
            assert_eq!(all.len(), 2);
            let remote = all.iter().find(|c| c.given_name == "Remote").unwrap().clone();
            assert_eq!(remote.emails[0].value, "r@x.it");

            // Nothing changed: nothing moves.
            let acc = account(&db, "u1", "acc").unwrap();
            assert_eq!(sync(&db, "u1", &acc).await.unwrap(), Report::default());

            // Edit locally, edit remotely, delete locally.
            let mut edited = store::require(&db, "u1", &local.id).unwrap();
            edited.nickname = "Lo".into();
            store::update(&db, "u1", &edited, true).unwrap();
            cards.lock().unwrap().insert("/dav/books/main/remote1.vcf".into(),
                (8, "BEGIN:VCARD\r\nVERSION:3.0\r\nN:Person;Remote;;;\r\nTITLE:Boss\r\nUID:r1\r\nEND:VCARD\r\n".into()));
            let r = sync(&db, "u1", &acc).await.unwrap();
            assert_eq!((r.uploaded, r.downloaded), (1, 1));
            assert!(cards.lock().unwrap().values().any(|(_, v)| v.contains("NICKNAME:Lo")));
            assert_eq!(store::require(&db, "u1", &remote.id).unwrap().title, "Boss");

            store::delete(&db, "u1", &local.id).unwrap();
            let r = sync(&db, "u1", &acc).await.unwrap();
            assert_eq!(r.deleted_remote, 1);
            assert_eq!(cards.lock().unwrap().len(), 1);

            // Deleted on the server: deleted here.
            cards.lock().unwrap().clear();
            let r = sync(&db, "u1", &acc).await.unwrap();
            assert_eq!(r.deleted_local, 1);
            assert!(store::list(&db, "u1").unwrap().is_empty());
            assert!(account(&db, "u1", "acc").unwrap().last_error.is_empty());
        });
    }

    #[test]
    fn who_is_given_the_password() {
        let ok = |a: &str, b: &str| keeps_password(&Url::parse(a).unwrap(), &Url::parse(b).unwrap());
        assert!(ok("https://contacts.icloud.com/", "https://p42-contacts.icloud.com/1/"));
        assert!(ok("https://me.example/.well-known/carddav", "https://dav.host.example/"));
        assert!(ok("http://nas.lan/dav", "http://nas.lan/dav/") && ok("http://a.example/", "https://a.example/"));
        assert!(!ok("https://dav.a.example/x", "https://evil.test/") && !ok("https://a.co.uk/x", "https://b.co.uk/"));
        assert!(!ok("https://a.example/.well-known/carddav", "http://a.example/") && !ok("http://10.0.0.1/", "http://10.0.0.1:81/") && !ok("https://10.0.0.1/", "https://9.0.0.1/"));
    }
}
