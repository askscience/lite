//! Accounts, provider presets, IMAP/SMTP connections, message parsing and
//! composing/sending. Folder and message sync lives in `sync.rs`, the
//! long-lived IMAP session in `session.rs`.

use std::borrow::Cow;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Mutex;

use io_email::client::EmailClientStd;
use io_smtp::rfc5321::types::domain::Domain;
use io_smtp::rfc5321::types::ehlo_domain::EhloDomain;
use io_smtp::rfc5321::types::forward_path::ForwardPath;
use io_smtp::rfc5321::types::local_part::LocalPart;
use io_smtp::rfc5321::types::mailbox::Mailbox;
use io_smtp::rfc5321::types::reverse_path::ReversePath;
use mail_parser::{MessageParser, MimeHeaders};
use pimalaya_stream::sasl::SaslLogin;
use pimalaya_stream::tls::Tls;
use secrecy::SecretString;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as Json};
use url::Url;

use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::{as_opt_text, as_text};

use crate::attach::OutAttachment;

/// A mail account as stored per user (v1: credentials in plaintext, single-tenant).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub label: String,
    pub email: String,
    pub provider: String,
    pub imap_host: String,
    pub imap_port: u16,
    pub imap_security: String, // "ssl" | "starttls" | "none"
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_security: String,
    pub username: String,
    pub password: String,
    pub verified: bool,
    pub verified_at: Option<String>,
    pub last_error: Option<String>,
}

impl Account {
    /// JSON for the window. The password is only included when explicitly
    /// asked (editing an account); never on list responses.
    pub fn to_json(&self, with_secret: bool) -> Json {
        let mut a = json!({
            "id": self.id,
            "label": self.label,
            "email": self.email,
            "provider": self.provider,
            "imap_host": self.imap_host,
            "imap_port": self.imap_port,
            "imap_security": self.imap_security,
            "smtp_host": self.smtp_host,
            "smtp_port": self.smtp_port,
            "smtp_security": self.smtp_security,
            "username": self.username,
            "verified": self.verified,
            "verified_at": self.verified_at,
            "last_error": self.last_error,
        });
        if with_secret {
            a["password"] = json!(self.password);
        }
        a
    }
}

/// Built-in provider presets so users never have to look up server settings.
pub struct Preset {
    pub provider: &'static str,
    pub label: &'static str,
    pub imap_host: &'static str,
    pub imap_port: u16,
    pub imap_security: &'static str,
    pub smtp_host: &'static str,
    pub smtp_port: u16,
    pub smtp_security: &'static str,
}

static PRESETS: &[Preset] = &[
    Preset { provider: "gmail", label: "Gmail", imap_host: "imap.gmail.com", imap_port: 993, imap_security: "ssl", smtp_host: "smtp.gmail.com", smtp_port: 465, smtp_security: "ssl" },
    Preset { provider: "outlook", label: "Outlook / Microsoft 365", imap_host: "outlook.office365.com", imap_port: 993, imap_security: "ssl", smtp_host: "smtp-mail.outlook.com", smtp_port: 587, smtp_security: "starttls" },
    Preset { provider: "yahoo", label: "Yahoo Mail", imap_host: "imap.mail.yahoo.com", imap_port: 993, imap_security: "ssl", smtp_host: "smtp.mail.yahoo.com", smtp_port: 465, smtp_security: "ssl" },
    Preset { provider: "icloud", label: "iCloud Mail", imap_host: "imap.mail.me.com", imap_port: 993, imap_security: "ssl", smtp_host: "smtp.mail.me.com", smtp_port: 587, smtp_security: "starttls" },
    Preset { provider: "zoho", label: "Zoho Mail", imap_host: "imap.zoho.com", imap_port: 993, imap_security: "ssl", smtp_host: "smtp.zoho.com", smtp_port: 465, smtp_security: "ssl" },
    Preset { provider: "fastmail", label: "Fastmail", imap_host: "imap.fastmail.com", imap_port: 993, imap_security: "ssl", smtp_host: "smtp.fastmail.com", smtp_port: 465, smtp_security: "ssl" },
    Preset { provider: "proton", label: "Proton Mail (via Bridge)", imap_host: "127.0.0.1", imap_port: 1143, imap_security: "none", smtp_host: "127.0.0.1", smtp_port: 1025, smtp_security: "none" },
];

pub fn preset_for(provider: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.provider == provider)
}

pub fn presets_json() -> Json {
    json!(PRESETS.iter().map(|p| json!({
        "provider": p.provider, "label": p.label,
        "imap_host": p.imap_host, "imap_port": p.imap_port, "imap_security": p.imap_security,
        "smtp_host": p.smtp_host, "smtp_port": p.smtp_port, "smtp_security": p.smtp_security,
    })).collect::<Vec<_>>())
}

// ── connection helpers ────────────────────────────────────────

fn imap_url(a: &Account) -> Result<Url, AppError> {
    let scheme = if a.imap_security == "ssl" { "imaps" } else { "imap" };
    Url::parse(&format!("{scheme}://{}:{}", a.imap_host, a.imap_port))
        .map_err(|e| AppError::BadRequest(format!("invalid IMAP url: {e}")))
}

fn smtp_url(a: &Account) -> Result<Url, AppError> {
    let scheme = if a.smtp_security == "ssl" { "smtps" } else { "smtp" };
    Url::parse(&format!("{scheme}://{}:{}", a.smtp_host, a.smtp_port))
        .map_err(|e| AppError::BadRequest(format!("invalid SMTP url: {e}")))
}

fn login(a: &Account) -> SaslLogin {
    SaslLogin {
        username: a.username.clone(),
        password: SecretString::from(a.password.clone()),
    }
}

pub(crate) fn connect_imap(a: &Account) -> Result<EmailClientStd, AppError> {
    let tls = Tls::default();
    let starttls = a.imap_security == "starttls";
    EmailClientStd::new()
        .connect_imap(&imap_url(a)?, &tls, starttls, Some(login(a)), None)
        .map_err(|e| AppError::BadRequest(format!("IMAP connection failed: {e}")))
}

fn connect_smtp(a: &Account) -> Result<EmailClientStd, AppError> {
    let tls = Tls::default();
    let starttls = a.smtp_security == "starttls";
    EmailClientStd::new()
        .connect_smtp(
            &smtp_url(a)?,
            &tls,
            starttls,
            EhloDomain::Domain(Domain(Cow::Borrowed("lite.local"))),
            Some(login(a)),
        )
        .map_err(|e| AppError::BadRequest(format!("SMTP connection failed: {e}")))
}

/// Run a blocking io-email operation on a blocking thread so the plugin's
/// single runtime thread stays responsive during network round-trips.
pub async fn blocking<T, F>(f: F) -> Result<T, AppError>
where
    F: FnOnce() -> Result<T, AppError> + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| AppError::Internal(format!("mail worker failed: {e}")))?
}

// ── account persistence (shared by routes and tools) ──────────

const COLUMNS: &str = "id, label, email, provider, imap_host, imap_port, imap_security, \
    smtp_host, smtp_port, smtp_security, username, password, verified, verified_at, last_error";
fn as_i64(v: &Value) -> i64 {
    match v {
        Value::Int(n) => *n,
        _ => 0,
    }
}
fn as_bool(v: &Value) -> bool {
    as_i64(v) != 0
}

fn account_from_row(r: &[Value]) -> Result<Account, AppError> {
    if r.len() < 15 {
        return Err(AppError::Internal("mail_accounts row shape mismatch".into()));
    }
    Ok(Account {
        id: as_text(&r[0]),
        label: as_text(&r[1]),
        email: as_text(&r[2]),
        provider: as_text(&r[3]),
        imap_host: as_text(&r[4]),
        imap_port: as_i64(&r[5]) as u16,
        imap_security: as_text(&r[6]),
        smtp_host: as_text(&r[7]),
        smtp_port: as_i64(&r[8]) as u16,
        smtp_security: as_text(&r[9]),
        username: as_text(&r[10]),
        password: crate::crypto::decrypt(&as_text(&r[11]))?,
        verified: as_bool(&r[12]),
        verified_at: as_opt_text(&r[13]),
        last_error: as_opt_text(&r[14]),
    })
}

/// Build an account and opportunistically re-encrypt a legacy plaintext
/// password row in place (lazy migration for accounts created before
/// encryption-at-rest landed).
fn account_from_row_migrating(db: &Db, uid: &str, r: &[Value]) -> Result<Account, AppError> {
    let account = account_from_row(r)?;
    if !account.password.is_empty() && !crate::crypto::is_encrypted(&as_text(&r[11])) {
        if let Err(e) = save_account(db, uid, &account) {
            tracing::warn!("mail: could not re-encrypt the stored password: {e}");
        }
    }
    Ok(account)
}

pub fn list_accounts(db: &Db, uid: &str) -> Result<Vec<Account>, AppError> {
    let rows = db.query(
        &format!("SELECT {COLUMNS} FROM mail_accounts WHERE user_id = ?1 ORDER BY created_at"),
        &[Value::text(uid)],
    )?;
    rows.iter()
        .map(|r| account_from_row_migrating(db, uid, r))
        .collect()
}

pub fn load_account(db: &Db, uid: &str, id: &str) -> Result<Account, AppError> {
    let rows = db.query(
        &format!("SELECT {COLUMNS} FROM mail_accounts WHERE id = ?1 AND user_id = ?2"),
        &[Value::text(id), Value::text(uid)],
    )?;
    let row = rows
        .first()
        .ok_or_else(|| AppError::NotFound("mail account not found".into()))?;
    account_from_row_migrating(db, uid, row)
}

pub fn load_account_by_email(db: &Db, uid: &str, email: &str) -> Result<Account, AppError> {
    let rows = db.query(
        &format!("SELECT {COLUMNS} FROM mail_accounts WHERE lower(email) = lower(?1) AND user_id = ?2"),
        &[Value::text(email), Value::text(uid)],
    )?;
    let row = rows
        .first()
        .ok_or_else(|| AppError::NotFound("mail account not found".into()))?;
    account_from_row_migrating(db, uid, row)
}

pub fn save_account(db: &Db, uid: &str, a: &Account) -> Result<(), AppError> {
    db.execute(
        "INSERT OR REPLACE INTO mail_accounts \
         (id, user_id, label, email, provider, imap_host, imap_port, imap_security, \
          smtp_host, smtp_port, smtp_security, username, password, verified, verified_at, last_error) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        &[
            Value::text(&a.id),
            Value::text(uid),
            Value::text(&a.label),
            Value::text(&a.email),
            Value::text(&a.provider),
            Value::text(&a.imap_host),
            Value::Int(a.imap_port as i64),
            Value::text(&a.imap_security),
            Value::text(&a.smtp_host),
            Value::Int(a.smtp_port as i64),
            Value::text(&a.smtp_security),
            Value::text(&a.username),
            Value::text(&crate::crypto::encrypt(&a.password)?),
            Value::Int(if a.verified { 1 } else { 0 }),
            Value::text(a.verified_at.clone().unwrap_or_default()),
            Value::text(a.last_error.clone().unwrap_or_default()),
        ],
    )?;
    Ok(())
}

pub fn delete_account(db: &Db, uid: &str, id: &str) -> Result<(), AppError> {
    let changed = db.execute(
        "DELETE FROM mail_accounts WHERE id = ?1 AND user_id = ?2",
        &[Value::text(id), Value::text(uid)],
    )?;
    if changed == 0 {
        return Err(AppError::NotFound("mail account not found".into()));
    }
    crate::session::stop(id);
    // Its messages leave the desktop search (read before the rows go).
    if let Ok(rows) = db.query(
        "SELECT id FROM mail_messages WHERE account_id = ?1 AND user_id = ?2",
        &[Value::text(id), Value::text(uid)],
    ) {
        crate::search::gone(uid, rows.iter().map(|r| lite_compat::util::as_text(&r[0])).collect());
    }
    // The account's cache, folder list, sync state, drafts and signature go
    // with it (best effort: the account row is already gone).
    for sql in [
        "DELETE FROM mail_messages WHERE account_id = ?1 AND user_id = ?2",
        "DELETE FROM mail_sync_state WHERE account_id = ?1 AND user_id = ?2",
        "DELETE FROM mail_folders WHERE account_id = ?1 AND user_id = ?2",
        "DELETE FROM mail_drafts WHERE account_id = ?1 AND user_id = ?2",
        "DELETE FROM mail_signatures WHERE account_id = ?1 AND user_id = ?2",
    ] {
        if let Err(e) = db.execute(sql, &[Value::text(id), Value::text(uid)]) {
            tracing::warn!("mail: account cleanup failed: {e}");
        }
    }
    Ok(())
}

/// Every verified account of every user (the sessions to start at load).
pub fn all_verified_accounts(db: &Db) -> Result<Vec<(String, Account)>, AppError> {
    let rows = db.query(
        &format!("SELECT user_id, {COLUMNS} FROM mail_accounts WHERE verified = 1 ORDER BY created_at"),
        &[],
    )?;
    let mut out = Vec::new();
    for r in rows {
        let user = as_text(&r[0]);
        match account_from_row(&r[1..]) {
            Ok(a) => out.push((user, a)),
            Err(e) => tracing::warn!("mail: skipping an unreadable account: {e}"),
        }
    }
    Ok(out)
}

/// Every address the user sends from (all accounts), lower-cased: what
/// reply-all leaves out.
pub fn own_addresses(db: &Db, uid: &str) -> Result<Vec<String>, AppError> {
    let rows = db.query(
        "SELECT email, username FROM mail_accounts WHERE user_id = ?1",
        &[Value::text(uid)],
    )?;
    let mut out: Vec<String> = Vec::new();
    for r in rows {
        for v in r {
            let s = as_text(&v).trim().to_ascii_lowercase();
            if s.contains('@') && !out.contains(&s) {
                out.push(s);
            }
        }
    }
    Ok(out)
}

/// Resolve the target account: an explicit id wins, else the first verified
/// account (the default used by the AI tools).
pub fn resolve_account(db: &Db, uid: &str, id: Option<&str>) -> Result<Account, AppError> {
    if let Some(id) = id {
        if let Ok(a) = load_account(db, uid, id) {
            return Ok(a);
        }
        // The docs/skills say "account id or email" — accept either.
        return load_account_by_email(db, uid, id);
    }
    let mut accounts = list_accounts(db, uid)?;
    accounts.retain(|a| a.verified);
    accounts
        .into_iter()
        .next()
        .ok_or_else(|| AppError::BadRequest("no verified mail account configured".into()))
}

/// Apply a provider preset to any empty server fields.
pub fn apply_preset(a: &mut Account) {
    if let Some(p) = preset_for(&a.provider) {
        if a.imap_host.is_empty() {
            a.imap_host = p.imap_host.into();
            a.imap_port = p.imap_port;
            a.imap_security = p.imap_security.into();
        }
        if a.smtp_host.is_empty() {
            a.smtp_host = p.smtp_host.into();
            a.smtp_port = p.smtp_port;
            a.smtp_security = p.smtp_security.into();
        }
    }
}

// ── operations ────────────────────────────────────────────────

/// Verify an account by connecting to IMAP and listing mailboxes.
pub async fn test_connection(a: Account) -> Result<(), AppError> {
    blocking(move || {
        let mut client = connect_imap(&a)?;
        client
            .list_mailboxes(false)
            .map_err(|e| AppError::BadRequest(format!("IMAP check failed: {e}")))?;
        Ok(())
    })
    .await
}

/// Largest message body the plugin will parse and cache. A hostile or merely
/// huge message (typically a large base64 attachment) must not exhaust host
/// memory; larger messages are cached from their headers only.
pub const MAX_MESSAGE_BYTES: usize = 32 * 1024 * 1024;

/// The message's raw RFC 5322 bytes, live from the provider over the
/// account's session (bounded by `MAX_MESSAGE_BYTES`). Attachments are read
/// from here: the cache keeps only their names and sizes.
pub async fn get_raw_message(user_id: &str, a: Account, folder: String, id: String) -> Result<Vec<u8>, AppError> {
    let uid: u32 = id
        .parse()
        .map_err(|_| AppError::BadRequest(format!("invalid message id {id}")))?;
    let folder = crate::cache::canon_folder(&folder);
    crate::session::with_conn(user_id, &a, move |c| {
        c.ensure_selected(&folder)?;
        let meta = c.fetch_meta(&uid.to_string())?;
        let size = meta.first().map(|m| m.size as usize).unwrap_or(0);
        if meta.is_empty() {
            return Err(AppError::NotFound("message not found on the server".into()));
        }
        if size > MAX_MESSAGE_BYTES {
            return Err(AppError::BadRequest(format!(
                "message is too large to open ({} MiB max)",
                MAX_MESSAGE_BYTES / (1024 * 1024)
            )));
        }
        c.fetch_full(&uid.to_string())?
            .into_iter()
            .next()
            .and_then(|f| f.raw)
            .ok_or_else(|| AppError::NotFound("message not found on the server".into()))
    })
    .await
}

pub async fn get_message(user_id: &str, a: Account, folder: String, id: String) -> Result<Json, AppError> {
    let raw = get_raw_message(user_id, a, folder, id.clone()).await?;
    parse_message(&id, &raw)
}

/// Message ids in a header (`In-Reply-To`, `References`), without brackets.
fn header_ids(v: &mail_parser::HeaderValue<'_>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |s: &str| {
        for part in s.split_whitespace() {
            let id = part.trim_matches(|c| c == '<' || c == '>' || c == ',').trim();
            if !id.is_empty() && !out.iter().any(|x| x == id) {
                out.push(id.to_string());
            }
        }
    };
    if let Some(list) = v.as_text_list() {
        for s in list {
            push(s);
        }
    } else if let Some(s) = v.as_text() {
        push(s);
    }
    out
}

/// Normalise a parsed date to UTC RFC 3339, so cached rows sort as strings.
fn utc_rfc3339(d: &mail_parser::DateTime) -> String {
    chrono::DateTime::from_timestamp(d.to_timestamp(), 0)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_else(|| d.to_rfc3339())
}

pub fn parse_message(id: &str, raw: &[u8]) -> Result<Json, AppError> {
    let msg = MessageParser::new()
        .parse(raw)
        .ok_or_else(|| AppError::BadRequest("could not parse message".into()))?;

    let addr_list = |addr: Option<&mail_parser::Address<'_>>| -> Vec<String> {
        match addr {
            Some(a) => a.iter().map(|x| mp_addr_str(x.name(), x.address())).collect(),
            None => Vec::new(),
        }
    };

    let addr_objs = |addr: Option<&mail_parser::Address<'_>>| -> Vec<Json> {
        match addr {
            Some(a) => a
                .iter()
                .map(|x| json!({ "name": x.name().unwrap_or(""), "email": x.address().unwrap_or("") }))
                .collect(),
            None => Vec::new(),
        }
    };

    let attachments: Vec<Json> = msg
        .attachments()
        .enumerate()
        .map(|(index, att)| {
            json!({
                "index": index,
                "filename": att.attachment_name().unwrap_or("attachment"),
                "content_type": att.content_type().map(|ct| ct.ctype().to_string()).unwrap_or_else(|| "application/octet-stream".into()),
                "size": att.len(),
                "cid": att.content_id().unwrap_or(""),
            })
        })
        .collect();

    let in_reply_to = header_ids(msg.in_reply_to()).into_iter().next().unwrap_or_default();
    let references = header_ids(msg.references());

    Ok(json!({
        "id": id,
        "subject": msg.subject().unwrap_or(""),
        "from": addr_list(msg.from()),
        "to": addr_list(msg.to()),
        "cc": addr_list(msg.cc()),
        "from_addresses": addr_objs(msg.from()),
        "to_addresses": addr_objs(msg.to()),
        "cc_addresses": addr_objs(msg.cc()),
        "reply_to_addresses": addr_objs(msg.reply_to()),
        "date": msg.date().map(utc_rfc3339),
        "message_id": msg.message_id(),
        "in_reply_to": in_reply_to,
        "references": references,
        "text": msg.body_text(0).map(|c| c.into_owned()).unwrap_or_default(),
        "html": msg.body_html(0).map(|c| c.into_owned()).unwrap_or_default(),
        "attachments": attachments,
    }))
}

fn mp_addr_str(name: Option<&str>, address: Option<&str>) -> String {
    match (name, address) {
        (Some(n), Some(e)) if !n.trim().is_empty() => format!("{n} <{e}>"),
        (_, Some(e)) => e.to_string(),
        (Some(n), None) => n.to_string(),
        _ => String::new(),
    }
}

// ── composing and sending ─────────────────────────────────────

/// Everything an outgoing message (or a draft) is built from.
#[derive(Debug, Clone, Default)]
pub struct Outgoing {
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: String,
    pub text: String,
    pub html: Option<String>,
    pub attachments: Vec<OutAttachment>,
    /// Message-ID being answered (no brackets).
    pub in_reply_to: Option<String>,
    /// The thread's Message-IDs, oldest first (no brackets).
    pub references: Vec<String>,
}

/// A fresh Message-ID on the sender's domain.
pub fn new_message_id(from_email: &str) -> String {
    let domain = from_email
        .rsplit_once('@')
        .map(|(_, d)| d.trim())
        .filter(|d| !d.is_empty())
        .unwrap_or("lite.local");
    format!("{}@{}", uuid::Uuid::new_v4().simple(), domain)
}

/// Build the RFC 5322 bytes: text only, or multipart/alternative (text +
/// HTML), with attachments and the threading headers.
pub fn build_raw(from: &str, m: &Outgoing, message_id: &str) -> Result<Vec<u8>, AppError> {
    build_raw_with(from, m, message_id, true)
}

/// `Name <email>`, `"Name" <email>` or a bare address as (name, address).
pub fn split_address(s: &str) -> (Option<String>, String) {
    let s = s.trim();
    if let (Some(lt), true) = (s.rfind('<'), s.ends_with('>')) {
        let email = s[lt + 1..s.len() - 1].trim().to_string();
        let name = s[..lt].trim().trim_matches('"').trim().to_string();
        return ((!name.is_empty()).then_some(name), email);
    }
    (None, s.to_string())
}

fn address_list(list: &[String]) -> mail_builder::headers::address::Address<'static> {
    mail_builder::headers::address::Address::new_list(
        list.iter()
            .map(|s| {
                let (name, email) = split_address(s);
                mail_builder::headers::address::Address::new_address(name, email)
            })
            .collect(),
    )
}

/// The bytes of a message; without `bcc_header` the Bcc recipients are left
/// out of the headers (what goes over SMTP: they must not see each other,
/// and nobody else may see them).
pub fn build_raw_with(from: &str, m: &Outgoing, message_id: &str, bcc_header: bool) -> Result<Vec<u8>, AppError> {
    let mut builder = mail_builder::MessageBuilder::new()
        .from(from.to_string())
        .message_id(message_id.to_string())
        .subject(m.subject.clone())
        .text_body(m.text.clone());
    if !m.to.is_empty() {
        builder = builder.to(address_list(&m.to));
    }
    if !m.cc.is_empty() {
        builder = builder.cc(address_list(&m.cc));
    }
    if bcc_header && !m.bcc.is_empty() {
        builder = builder.bcc(address_list(&m.bcc));
    }
    if let Some(parent) = m.in_reply_to.as_deref().filter(|s| !s.is_empty()) {
        builder = builder.in_reply_to(parent.to_string());
    }
    if !m.references.is_empty() {
        builder = builder.references(m.references.clone());
    }
    if let Some(h) = m.html.as_deref() {
        if !h.trim().is_empty() {
            builder = builder.html_body(h.to_string());
        }
    }
    for att in &m.attachments {
        builder = builder.attachment(att.content_type.clone(), att.filename.clone(), att.bytes.clone());
    }
    builder
        .write_to_vec()
        .map_err(|e| AppError::BadRequest(format!("build message failed: {e}")))
}

/// In-memory send dedup: the agent occasionally emits `mail_send` twice in a
/// row (e.g. once as `mail.mail_send`, once as `mail_send`). Skip a repeat of
/// an identical message within a short window so it isn't delivered twice.
static RECENT_SENDS: Mutex<Vec<(i64, u64)>> = Mutex::new(Vec::new());
const DEDUP_WINDOW_MS: i64 = 10_000;

fn send_fingerprint(account_id: &str, user_id: &str, m: &Outgoing) -> u64 {
    let mut h = DefaultHasher::new();
    // Scope the fingerprint per account and user: it is a process-global
    // table, and without these two users/accounts sending the same message
    // would silently drop the second send.
    account_id.hash(&mut h);
    user_id.hash(&mut h);
    m.to.hash(&mut h);
    m.cc.hash(&mut h);
    m.bcc.hash(&mut h);
    m.subject.hash(&mut h);
    m.text.hash(&mut h);
    m.html.hash(&mut h);
    m.in_reply_to.hash(&mut h);
    for att in &m.attachments {
        att.filename.hash(&mut h);
        att.bytes.hash(&mut h);
    }
    h.finish()
}

/// An SMTP mailbox for a bare address (`None` when it has no `@`, or spaces
/// or brackets that would break the command).
fn mailbox(addr: &str) -> Option<Mailbox<'static>> {
    let addr = addr.trim();
    let (local, domain) = addr.rsplit_once('@')?;
    let bad = |s: &str| s.is_empty() || s.chars().any(|c| c.is_whitespace() || c.is_control() || "<>".contains(c));
    if bad(local) || bad(domain) {
        return None;
    }
    Some(Mailbox { local_part: LocalPart(Cow::Owned(local.to_string())), domain: EhloDomain::Domain(Domain(Cow::Owned(domain.to_string()))) })
}

/// What a send produced.
pub struct Sent {
    /// False when an identical message was just sent (duplicate skipped).
    pub sent: bool,
    pub message_id: String,
}

pub async fn send(a: Account, user_id: &str, m: Outgoing) -> Result<Sent, AppError> {
    let fp = send_fingerprint(&a.id, user_id, &m);
    let now = chrono::Utc::now().timestamp_millis();
    {
        let mut recents = RECENT_SENDS.lock().unwrap_or_else(|e| e.into_inner());
        recents.retain(|(t, _)| now - t <= DEDUP_WINDOW_MS);
        if recents.iter().any(|(_, f)| *f == fp) {
            return Ok(Sent { sent: false, message_id: String::new() });
        }
        recents.push((now, fp));
    }

    let message_id = new_message_id(&a.email);
    let mid = message_id.clone();
    let result = blocking(move || {
        // The envelope names every recipient, Bcc included; the headers
        // that travel leave the Bcc out.
        let raw = build_raw_with(&a.email, &m, &mid, false)?;
        let from = mailbox(&a.email).ok_or_else(|| AppError::BadRequest(format!("invalid sender address {}", a.email)))?;
        let mut rcpts = Vec::new();
        for r in m.to.iter().chain(&m.cc).chain(&m.bcc) {
            let (_, addr) = split_address(r);
            let mb = mailbox(&addr).ok_or_else(|| AppError::BadRequest(format!("invalid recipient address {addr}")))?;
            rcpts.push(ForwardPath(mb));
        }
        let mut client = connect_smtp(&a)?;
        let smtp = client.smtp.as_mut().ok_or_else(|| AppError::Internal("no SMTP connection".into()))?;
        smtp.inner
            .send(ReversePath::Mailbox(from), rcpts, raw)
            .map_err(|e| AppError::BadRequest(format!("send failed: {e}")))?;
        Ok(())
    })
    .await;

    // If the send failed, drop the fingerprint so a retry is allowed.
    if result.is_err() {
        let mut recents = RECENT_SENDS.lock().unwrap_or_else(|e| e.into_inner());
        recents.retain(|(_, f)| *f != fp);
    }
    result.map(|_| Sent { sent: true, message_id })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsed_messages_carry_threading_headers() {
        let raw = b"From: Ann <ann@example.com>\r\nTo: bob@example.com\r\nReply-To: list@example.com\r\n\
Subject: Re: plan\r\nMessage-ID: <c@example.com>\r\nIn-Reply-To: <b@example.com>\r\n\
References: <a@example.com> <b@example.com>\r\nDate: Mon, 2 Mar 2026 10:00:00 +0100\r\n\r\nok\r\n";
        let m = parse_message("7", raw).unwrap();
        assert_eq!(m["message_id"], "c@example.com");
        assert_eq!(m["in_reply_to"], "b@example.com");
        assert_eq!(m["references"], json!(["a@example.com", "b@example.com"]));
        assert_eq!(m["reply_to_addresses"][0]["email"], "list@example.com");
        assert_eq!(m["date"], "2026-03-02T09:00:00Z");
    }

    #[test]
    fn built_replies_have_threading_headers_and_alternative_parts() {
        let out = Outgoing {
            to: vec!["ann@example.com".into()],
            subject: "Re: plan".into(),
            text: "Sounds good".into(),
            html: Some("<p>Sounds <b>good</b></p>".into()),
            in_reply_to: Some("b@example.com".into()),
            references: vec!["a@example.com".into(), "b@example.com".into()],
            ..Default::default()
        };
        let raw = build_raw("me@example.com", &out, "x1@example.com").unwrap();
        let text = String::from_utf8_lossy(&raw);
        assert!(text.contains("In-Reply-To: <b@example.com>"), "{text}");
        assert!(text.contains("References: <a@example.com> <b@example.com>"), "{text}");
        assert!(text.contains("Message-ID: <x1@example.com>"), "{text}");
        assert!(text.contains("multipart/alternative"), "{text}");
        let parsed = parse_message("1", &raw).unwrap();
        assert_eq!(parsed["text"], "Sounds good");
        assert!(parsed["html"].as_str().unwrap().contains("<b>good</b>"));
    }

    #[test]
    fn display_names_stay_apart_from_addresses_and_bcc_stays_hidden() {
        assert_eq!(split_address("Ann Lee <ann@example.com>"), (Some("Ann Lee".into()), "ann@example.com".into()));
        assert_eq!(split_address("\"Lee, Ann\" <ann@example.com>"), (Some("Lee, Ann".into()), "ann@example.com".into()));
        assert_eq!(split_address(" bob@example.com "), (None, "bob@example.com".into()));
        let out = Outgoing { to: vec!["Ann Lee <ann@example.com>".into()], bcc: vec!["eve@example.com".into()], subject: "s".into(), text: "t".into(), ..Default::default() };
        let raw = String::from_utf8(build_raw_with("me@example.com", &out, "x@example.com", false).unwrap()).unwrap();
        assert!(raw.contains("To: \"Ann Lee\" <ann@example.com>") || raw.contains("To: Ann Lee <ann@example.com>"), "{raw}");
        assert!(!raw.contains("eve@example.com"), "{raw}");
        let kept = String::from_utf8(build_raw("me@example.com", &out, "x@example.com").unwrap()).unwrap();
        assert!(kept.contains("eve@example.com"), "the copy in Sent keeps the Bcc");
        assert!(mailbox("a b@x.org").is_none() && mailbox("nobody").is_none());
        assert_eq!(mailbox("ann@example.com").unwrap().to_string(), "ann@example.com");
    }

    #[test]
    fn message_ids_use_the_sender_domain() {
        assert!(new_message_id("me@example.org").ends_with("@example.org"));
        assert!(new_message_id("broken").ends_with("@lite.local"));
    }
}
