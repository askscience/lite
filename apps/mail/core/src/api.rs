//! What LiteAura's `/api/mail/*` routes and `mail_*` tools did, as plain
//! functions on the database: the window calls them on its runtime, the MCP
//! server (`lite-mail --mcp`) on its own. Written by hand from the plugin's
//! `routes.rs` and `tools/mod.rs`, with the same JSON shapes.

use serde::Deserialize;
use serde_json::{json, Value as Json};

use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::as_text;

use crate::attach::{self, OutAttachment};
use crate::cache;
use crate::compose;
use crate::drafts;
use crate::mail::{self, Account};
use crate::session;
use crate::sync;

fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339()
}

/// Account JSON for the window, with its signature (never the password).
pub fn account_json(db: &Db, uid: &str, a: &Account) -> Json {
    let mut j = a.to_json(false);
    let (text, html) = cache::signature(db, uid, &a.id).unwrap_or_default();
    j["signature_text"] = json!(text);
    j["signature_html"] = json!(html);
    j
}

/// Start or stop the account's session after a verification result.
pub fn follow_verification(uid: &str, a: &Account) {
    if a.verified {
        session::ensure(uid, a);
    } else {
        session::stop(&a.id);
    }
}

/// The folder a request names: `starred` (or `flagged`) is the starred view.
pub fn wire_folder(folder: Option<&str>) -> String {
    match folder.map(str::trim) {
        Some("starred") | Some("flagged") => cache::STARRED.to_string(),
        Some(f) if !f.is_empty() => cache::canon_folder(f),
        _ => "INBOX".into(),
    }
}

/// Where a message lives for the model: the pseudo-folder never leaks.
pub fn shown_folder(folder: &str) -> &str {
    if folder == cache::STARRED {
        "starred"
    } else {
        folder
    }
}

// ── status and accounts ──────────────────────────────────────

pub fn status(db: &Db, uid: &str) -> Result<Json, AppError> {
    let accounts = mail::list_accounts(db, uid)?;
    Ok(json!({
        "configured": accounts.iter().any(|a| a.verified),
        "accounts": accounts.iter().map(|a| account_json(db, uid, a)).collect::<Vec<_>>(),
        "presets": mail::presets_json(),
    }))
}

/// The add-account form (and the test of an unsaved one).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AccountInput {
    pub label: Option<String>,
    pub email: String,
    pub provider: Option<String>,
    pub imap_host: Option<String>,
    pub imap_port: Option<u16>,
    pub imap_security: Option<String>,
    pub smtp_host: Option<String>,
    pub smtp_port: Option<u16>,
    pub smtp_security: Option<String>,
    pub username: Option<String>,
    pub password: String,
}

fn new_account(body: &AccountInput) -> Account {
    let mut a = Account {
        id: uuid::Uuid::new_v4().to_string(),
        label: body.label.clone().filter(|l| !l.trim().is_empty()).unwrap_or_else(|| body.email.clone()),
        email: body.email.trim().to_string(),
        provider: body.provider.clone().unwrap_or_else(|| "custom".into()),
        imap_host: body.imap_host.clone().unwrap_or_default().trim().to_string(),
        imap_port: body.imap_port.unwrap_or(993),
        imap_security: body.imap_security.clone().unwrap_or_else(|| "ssl".into()),
        smtp_host: body.smtp_host.clone().unwrap_or_default().trim().to_string(),
        smtp_port: body.smtp_port.unwrap_or(465),
        smtp_security: body.smtp_security.clone().unwrap_or_else(|| "ssl".into()),
        username: body.username.clone().filter(|u| !u.trim().is_empty()).unwrap_or_else(|| body.email.trim().to_string()),
        password: body.password.clone(),
        verified: false,
        verified_at: None,
        last_error: None,
    };
    mail::apply_preset(&mut a);
    a
}

async fn verify(a: &mut Account) {
    match mail::test_connection(a.clone()).await {
        Ok(()) => {
            a.verified = true;
            a.verified_at = Some(now_iso());
            a.last_error = None;
        }
        Err(e) => {
            a.verified = false;
            a.last_error = Some(e.to_string());
        }
    }
}

/// Add an account; with `test`, verify it first (saved either way, with the
/// error when the check failed, as LiteAura did).
pub async fn account_create(db: &Db, uid: &str, body: AccountInput, test: bool) -> Result<Json, AppError> {
    let mut a = new_account(&body);
    if test {
        verify(&mut a).await;
    }
    mail::save_account(db, uid, &a)?;
    follow_verification(uid, &a);
    sync::bump(uid);
    Ok(account_json(db, uid, &a))
}

/// Check a saved account again (`id`, an optional new password) or an
/// unsaved form.
pub async fn account_test(db: &Db, uid: &str, id: Option<&str>, password: Option<String>, form: Option<AccountInput>) -> Result<Json, AppError> {
    let mut a = match (id, form) {
        (Some(id), _) => mail::load_account(db, uid, id)?,
        (None, Some(f)) => new_account(&f),
        (None, None) => return Err(AppError::BadRequest("account id or form required".into())),
    };
    if let Some(pw) = password {
        a.password = pw;
    }
    mail::apply_preset(&mut a);
    verify(&mut a).await;
    if id.is_some() {
        mail::save_account(db, uid, &a)?;
        follow_verification(uid, &a);
        sync::bump(uid);
    }
    Ok(json!({ "ok": a.verified, "error": a.last_error, "account": a.to_json(false) }))
}

/// Changes to a saved account; any server or credential change asks for a
/// new check.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AccountUpdate {
    pub label: Option<String>,
    pub password: Option<String>,
    pub username: Option<String>,
    pub email: Option<String>,
    pub imap_host: Option<String>,
    pub imap_port: Option<u16>,
    pub imap_security: Option<String>,
    pub smtp_host: Option<String>,
    pub smtp_port: Option<u16>,
    pub smtp_security: Option<String>,
    pub signature_text: Option<String>,
    pub signature_html: Option<String>,
}

pub fn account_update(db: &Db, uid: &str, id: &str, body: AccountUpdate) -> Result<Json, AppError> {
    let mut a = mail::load_account(db, uid, id)?;
    let mut creds = false;
    if let Some(v) = body.label {
        a.label = v;
    }
    macro_rules! cred {
        ($field:ident) => {
            if let Some(v) = body.$field {
                if a.$field != v {
                    a.$field = v;
                    creds = true;
                }
            }
        };
    }
    cred!(email);
    cred!(username);
    cred!(imap_host);
    cred!(imap_port);
    cred!(imap_security);
    cred!(smtp_host);
    cred!(smtp_port);
    cred!(smtp_security);
    if let Some(v) = body.password.filter(|p| !p.is_empty()) {
        if a.password != v {
            a.password = v;
            creds = true;
        }
    }
    if creds {
        a.verified = false;
        a.last_error = None;
    }
    mail::save_account(db, uid, &a)?;
    if body.signature_text.is_some() || body.signature_html.is_some() {
        let (old_text, old_html) = cache::signature(db, uid, &a.id)?;
        cache::set_signature(
            db,
            uid,
            &a.id,
            body.signature_text.as_deref().unwrap_or(&old_text),
            body.signature_html.as_deref().unwrap_or(&old_html),
        )?;
    }
    if creds {
        session::stop(&a.id);
    }
    sync::bump(uid);
    Ok(account_json(db, uid, &a))
}

pub fn account_delete(db: &Db, uid: &str, id: &str) -> Result<Json, AppError> {
    mail::delete_account(db, uid, id)?;
    sync::bump(uid);
    Ok(json!({ "deleted": true }))
}

// ── folders, lists, messages ─────────────────────────────────

pub async fn folders(db: &Db, uid: &str, account: Option<&str>, refresh: bool) -> Result<Json, AppError> {
    let a = mail::resolve_account(db, uid, account)?;
    let list = sync::folders(db, uid, &a, refresh).await?;
    let starred = cache::count_filtered(db, uid, &a.id, cache::STARRED, cache::Filter::All)?;
    Ok(json!({
        "account": a.id,
        "folders": list.iter().map(|f| f.to_json()).collect::<Vec<_>>(),
        "starred": starred,
        "roles": {
            "archive": cache::folder_for_role(&list, "\\Archive"),
            "trash": cache::folder_for_role(&list, "\\Trash"),
            "drafts": cache::folder_for_role(&list, "\\Drafts"),
            "sent": cache::folder_for_role(&list, "\\Sent"),
            "junk": cache::folder_for_role(&list, "\\Junk"),
        },
    }))
}

/// What a list asks for.
#[derive(Debug, Clone, Default)]
pub struct ListQuery {
    pub account: Option<String>,
    pub folder: Option<String>,
    pub page: u32,
    pub filter: Option<String>,
    pub threads: bool,
    /// Sync first when the folder is older than a minute (the tools); the
    /// window answers from the cache and refreshes in the background.
    pub wait: bool,
}

pub async fn list(db: &Db, uid: &str, q: &ListQuery) -> Result<Json, AppError> {
    let a = mail::resolve_account(db, uid, q.account.as_deref())?;
    let folder = wire_folder(q.folder.as_deref());
    let filter = cache::Filter::parse(q.filter.as_deref());
    sync::ensure_fresh(db, uid, &a, &folder, q.wait).await?;
    let offset = q.page as usize * cache::PAGE_SIZE;
    let (messages, total) = if q.threads {
        (
            cache::list_threads(db, uid, &a.id, &folder, filter, cache::PAGE_SIZE, offset)?,
            cache::count_threads(db, uid, &a.id, &folder, filter)?,
        )
    } else {
        (
            cache::list_filtered(db, uid, &a.id, &folder, filter, cache::PAGE_SIZE, offset)?,
            cache::count_filtered(db, uid, &a.id, &folder, filter)?,
        )
    };
    Ok(json!({ "account": a.id, "folder": shown_folder(&folder), "messages": messages, "total": total, "page": q.page, "threads": q.threads }))
}

pub async fn search(db: &Db, uid: &str, account: Option<&str>, folder: Option<&str>, query: &str) -> Result<Json, AppError> {
    let a = mail::resolve_account(db, uid, account)?;
    let folder = folder.map(str::trim).filter(|f| !f.is_empty() && *f != "starred");
    sync::backfill_for_search(db, uid, &a, folder).await?;
    let messages = cache::search(db, uid, Some(&a.id), folder, query, cache::PAGE_SIZE)?;
    Ok(json!({ "account": a.id, "messages": messages, "query": query }))
}

/// A manual sync: the folder now, the folder list in the background.
pub async fn sync_now(db: &Db, uid: &str, account: Option<&str>, folder: Option<&str>) -> Result<Json, AppError> {
    let a = mail::resolve_account(db, uid, account)?;
    let folder = wire_folder(folder);
    if folder == cache::STARRED {
        sync::refresh_folders(db, uid, &a).await?;
        return sync::sync_folder(db, uid, a, "INBOX".into()).await;
    }
    let summary = sync::sync_folder(db, uid, a.clone(), folder).await?;
    let user = uid.to_string();
    sync::spawn(async move {
        if let Some(db) = sync::shared_db() {
            let _ = sync::refresh_folders(db, &user, &a).await;
        }
    });
    Ok(summary)
}

/// The real folder of a message opened from the starred view.
pub fn find_folder(db: &Db, uid: &str, account_id: &str, id: &str) -> Result<String, AppError> {
    let rows = db.query(
        "SELECT folder FROM mail_messages WHERE user_id = ?1 AND account_id = ?2 AND uid = ?3 \
         ORDER BY flagged DESC, CASE WHEN folder = 'INBOX' THEN 0 ELSE 1 END LIMIT 1",
        &[Value::text(uid), Value::text(account_id), Value::text(id)],
    )?;
    rows.first()
        .map(|r| as_text(&r[0]))
        .filter(|f| !f.is_empty())
        .ok_or_else(|| AppError::NotFound("message not found in the cache; pass its folder".into()))
}

/// A folder as the caller named it, the starred view resolved to the
/// message's own folder.
pub fn real_folder(db: &Db, uid: &str, account_id: &str, folder: &str, id: &str) -> Result<String, AppError> {
    if folder == cache::STARRED {
        find_folder(db, uid, account_id, id)
    } else {
        Ok(folder.to_string())
    }
}

/// One full message (fetched and cached once when the cache has no body),
/// with its folder and account address.
pub async fn message(db: &Db, uid: &str, account: Option<&str>, folder: Option<&str>, id: &str) -> Result<Json, AppError> {
    let a = mail::resolve_account(db, uid, account)?;
    let folder = real_folder(db, uid, &a.id, &wire_folder(folder), id)?;
    let mut m = compose::load_message(db, uid, &a, &folder, id).await?;
    if let Some(o) = m.as_object_mut() {
        o.insert("folder".into(), json!(folder));
        o.insert("account".into(), json!(a.email));
        o.insert("account_id".into(), json!(a.id));
    }
    Ok(m)
}

/// The whole conversation of a message (oldest first), full messages.
pub async fn thread(db: &Db, uid: &str, account: Option<&str>, folder: Option<&str>, id: &str) -> Result<Json, AppError> {
    let a = mail::resolve_account(db, uid, account)?;
    let folder = real_folder(db, uid, &a.id, &wire_folder(folder), id)?;
    let msg = compose::load_message(db, uid, &a, &folder, id).await?;
    let thread_id = msg["thread_id"].as_str().unwrap_or("").to_string();
    let mut messages = if thread_id.is_empty() { Vec::new() } else { cache::thread_messages(db, uid, &a.id, &thread_id)? };
    if messages.is_empty() {
        messages.push(msg);
    }
    Ok(json!({ "thread_id": thread_id, "folder": shown_folder(&folder), "messages": messages }))
}

/// A reply, reply all or forward prepared for the compose, with the
/// account's signature.
pub async fn reply(db: &Db, uid: &str, account: Option<&str>, folder: Option<&str>, id: &str, mode: compose::Mode) -> Result<Json, AppError> {
    let a = mail::resolve_account(db, uid, account)?;
    let folder = real_folder(db, uid, &a.id, &wire_folder(folder), id)?;
    let mut prepared = compose::prepare(db, uid, &a, &folder, id, mode).await?;
    let (text, html) = cache::signature(db, uid, &a.id)?;
    prepared["signature_text"] = json!(text);
    prepared["signature_html"] = json!(html);
    Ok(prepared)
}

// ── sending ──────────────────────────────────────────────────

/// What a send carries besides the attachments.
#[derive(Debug, Clone, Default)]
pub struct SendInput {
    pub account: Option<String>,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: String,
    pub text: String,
    pub html: Option<String>,
    /// A reply: `(folder, id)` of the cached message answered (threading
    /// headers from it; marked answered once sent).
    pub reply_to: Option<(String, String)>,
    /// A forward: `(folder, id)` of the cached message forwarded.
    pub forward_of: Option<(String, String)>,
    /// Explicit threading headers when no message is referenced.
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    /// The draft this message was saved as: deleted once sent.
    pub draft_id: Option<String>,
}

/// Refuse an email with neither a subject nor a body.
pub fn check_has_content(subject: &str, body: &str) -> Result<(), AppError> {
    if subject.trim().is_empty() && body.trim().is_empty() {
        return Err(AppError::BadRequest("mail_send needs a subject or a body; refusing to send an empty email".into()));
    }
    Ok(())
}

/// Send: threading headers from the answered message, SMTP, the original
/// marked answered, the draft dropped, a copy kept in Sent.
pub async fn send(db: &Db, uid: &str, body: SendInput, attachments: Vec<OutAttachment>) -> Result<Json, AppError> {
    if body.to.is_empty() {
        return Err(AppError::BadRequest("at least one recipient required".into()));
    }
    let a = mail::resolve_account(db, uid, body.account.as_deref())?;
    let mut in_reply_to = body.in_reply_to.clone().filter(|s| !s.trim().is_empty());
    let mut references = body.references.clone();
    if let Some((f, id)) = &body.reply_to {
        let (irt, refs) = compose::threading_for(db, uid, &a, &wire_folder(Some(f)), id, false).await?;
        in_reply_to = irt.or(in_reply_to);
        references = refs;
    } else if let Some((f, id)) = &body.forward_of {
        let (_, refs) = compose::threading_for(db, uid, &a, &wire_folder(Some(f)), id, true).await?;
        references = refs;
    }
    let count = attachments.len();
    let names: Vec<String> = attachments.iter().map(|x| x.filename.clone()).collect();
    let out = mail::Outgoing {
        to: body.to.clone(),
        cc: body.cc.clone(),
        bcc: body.bcc.clone(),
        subject: body.subject.clone(),
        text: body.text.clone(),
        html: body.html.clone(),
        attachments,
        in_reply_to,
        references,
    };
    let copy = out.clone();
    let sent = mail::send(a.clone(), uid, out).await?;
    if sent.sent {
        keep_sent_copy(db, uid, &a, &copy, &sent.message_id).await;
        if let Some((f, id)) = body.reply_to {
            let folder = wire_folder(Some(&f));
            if let Err(e) = sync::set_flag(db, uid, &a, &folder, vec![id], "answered", true).await {
                tracing::warn!("mail: could not mark the original answered: {e}");
            }
        }
        if let Some(d) = body.draft_id.filter(|d| !d.is_empty()) {
            if let Err(e) = drafts::remove(db, uid, &a, &d).await {
                tracing::warn!("mail: could not delete the sent draft: {e}");
            }
        }
        sync::bump(uid);
    }
    Ok(json!({ "to": body.to, "sent": sent.sent, "attachments": names, "count": count, "message_id": sent.message_id }))
}

/// A copy of a sent message in the account's Sent folder (with its Bcc), as
/// mail apps keep one. Gmail files it on its own; a server without a Sent
/// folder gets none. A failure only logs: the message went out.
async fn keep_sent_copy(db: &Db, uid: &str, a: &mail::Account, m: &mail::Outgoing, message_id: &str) {
    if a.provider == "gmail" || message_id.is_empty() {
        return;
    }
    let Some(folder) = cache::folders(db, uid, &a.id).ok().and_then(|l| cache::folder_for_role(&l, "\\Sent")) else { return };
    let raw = match mail::build_raw(&a.email, m, message_id) {
        Ok(r) => r,
        Err(e) => return tracing::warn!("mail: could not build the Sent copy: {e}"),
    };
    let f = folder.clone();
    if let Err(e) = session::with_conn(uid, a, move |c| c.append(&f, &["\\Seen"], raw)).await {
        tracing::warn!("mail: could not keep a copy in {folder}: {e}");
    }
}

// ── attachments ──────────────────────────────────────────────

pub async fn attachment(db: &Db, uid: &str, account: Option<&str>, folder: Option<&str>, id: &str, index: usize) -> Result<attach::InAttachment, AppError> {
    let a = mail::resolve_account(db, uid, account)?;
    let folder = real_folder(db, uid, &a.id, &wire_folder(folder), id)?;
    attach::fetch_attachment(uid, a, folder, id.to_string(), index).await
}

/// The pictures a message carries for its own text, by content id.
pub async fn inline_pictures(db: &Db, uid: &str, account: Option<&str>, folder: Option<&str>, id: &str) -> Result<Vec<(String, Vec<u8>)>, AppError> {
    let a = mail::resolve_account(db, uid, account)?;
    let folder = real_folder(db, uid, &a.id, &wire_folder(folder), id)?;
    attach::fetch_inline(uid, a, folder, id.to_string()).await
}

/// Save one attachment into the home (`dir` home-relative, default
/// Downloads); returns its home-relative path.
#[allow(clippy::too_many_arguments)]
pub async fn attachment_save(db: &Db, uid: &str, home: &str, account: Option<&str>, folder: Option<&str>, id: &str, index: usize, dir: Option<&str>) -> Result<Json, AppError> {
    let att = attachment(db, uid, account, folder, id, index).await?;
    let dir = dir.map(str::trim).filter(|d| !d.is_empty()).unwrap_or("Downloads");
    let path = attach::save_into_home(uid, Some(home), dir, &att.filename, &att.bytes)?;
    Ok(json!({ "path": path, "name": att.filename, "dir": dir, "size": att.bytes.len() }))
}

// ── actions ──────────────────────────────────────────────────

/// Read and star state, on the server too.
pub async fn flag(db: &Db, uid: &str, account: Option<&str>, folder: Option<&str>, ids: Vec<String>, seen: Option<bool>, flagged: Option<bool>) -> Result<Json, AppError> {
    if ids.is_empty() {
        return Err(AppError::BadRequest("message id required".into()));
    }
    if seen.is_none() && flagged.is_none() {
        return Err(AppError::BadRequest("seen or flagged required".into()));
    }
    let a = mail::resolve_account(db, uid, account)?;
    let folder = real_folder(db, uid, &a.id, &wire_folder(folder), &ids[0])?;
    if let Some(on) = seen {
        sync::set_flag(db, uid, &a, &folder, ids.clone(), "seen", on).await?;
    }
    if let Some(on) = flagged {
        sync::set_flag(db, uid, &a, &folder, ids.clone(), "flagged", on).await?;
    }
    Ok(json!({ "count": ids.len(), "folder": folder, "seen": seen, "flagged": flagged }))
}

pub async fn move_to(db: &Db, uid: &str, account: Option<&str>, folder: Option<&str>, ids: Vec<String>, to: &str) -> Result<Json, AppError> {
    if ids.is_empty() {
        return Err(AppError::BadRequest("message id required".into()));
    }
    if to.trim().is_empty() {
        return Err(AppError::BadRequest("destination folder required".into()));
    }
    let a = mail::resolve_account(db, uid, account)?;
    let folder = real_folder(db, uid, &a.id, &wire_folder(folder), &ids[0])?;
    sync::move_messages(db, uid, &a, &folder, ids, to).await
}

pub async fn archive(db: &Db, uid: &str, account: Option<&str>, folder: Option<&str>, ids: Vec<String>) -> Result<Json, AppError> {
    if ids.is_empty() {
        return Err(AppError::BadRequest("message id required".into()));
    }
    let a = mail::resolve_account(db, uid, account)?;
    let folder = real_folder(db, uid, &a.id, &wire_folder(folder), &ids[0])?;
    sync::archive(db, uid, &a, &folder, ids).await
}

/// Delete from the window: to Trash, or for good from Trash itself.
pub async fn delete(db: &Db, uid: &str, account: Option<&str>, folder: Option<&str>, ids: Vec<String>) -> Result<Json, AppError> {
    if ids.is_empty() {
        return Err(AppError::BadRequest("message id required".into()));
    }
    let a = mail::resolve_account(db, uid, account)?;
    let folder = real_folder(db, uid, &a.id, &wire_folder(folder), &ids[0])?;
    sync::delete(db, uid, &a, &folder, ids).await
}

/// Delete from the assistant: only ever to Trash.
pub async fn trash_only(db: &Db, uid: &str, account: Option<&str>, folder: Option<&str>, ids: Vec<String>) -> Result<Json, AppError> {
    if ids.is_empty() {
        return Err(AppError::BadRequest("message id required".into()));
    }
    let a = mail::resolve_account(db, uid, account)?;
    let folder = real_folder(db, uid, &a.id, &wire_folder(folder), &ids[0])?;
    let Some(trash) = sync::role_folder(db, uid, &a, "\\Trash").await? else {
        return Err(AppError::BadRequest("this account has no Trash folder; the assistant does not delete mail for good".into()));
    };
    if trash == folder {
        return Err(AppError::BadRequest("these messages are already in Trash; the assistant does not delete mail for good".into()));
    }
    let mut r = sync::move_messages(db, uid, &a, &folder, ids, &trash).await?;
    r["deleted"] = json!(true);
    r["trash"] = json!(trash);
    Ok(r)
}

// ── drafts ───────────────────────────────────────────────────

pub fn drafts_list(db: &Db, uid: &str, account: Option<&str>) -> Result<Json, AppError> {
    let account = match account {
        Some(a) => Some(mail::resolve_account(db, uid, Some(a))?.id),
        None => None,
    };
    Ok(json!({ "drafts": drafts::list(db, uid, account.as_deref())? }))
}

pub async fn draft_save(db: &Db, uid: &str, body: drafts::DraftInput) -> Result<Json, AppError> {
    let a = mail::resolve_account(db, uid, body.account_id.as_deref())?;
    drafts::save(db, uid, &a, body).await
}

pub async fn draft_delete(db: &Db, uid: &str, id: &str) -> Result<Json, AppError> {
    let d = drafts::get(db, uid, id)?.ok_or_else(|| AppError::NotFound("draft not found".into()))?;
    let a = mail::resolve_account(db, uid, d["account_id"].as_str())?;
    Ok(json!({ "deleted": drafts::remove(db, uid, &a, id).await? }))
}

/// Reopen a message of the Drafts folder in the compose.
pub async fn draft_open(db: &Db, uid: &str, account: Option<&str>, folder: Option<&str>, id: &str) -> Result<Json, AppError> {
    let a = mail::resolve_account(db, uid, account)?;
    drafts::open_message(db, uid, &a, &wire_folder(folder), id).await
}

// ── the assistant's helpers (tools/mod.rs) ───────────────────

/// Bound a body for the model's context.
pub fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let cut: String = text.chars().take(max).collect();
    format!("{cut}\n[... truncated]")
}

/// A list of strings, or one string (comma- or semicolon-separated): models
/// often pass `"to":"a@x.com"` for a single recipient.
pub fn str_array(v: &Json) -> Vec<String> {
    if let Some(s) = v.as_str() {
        return s.split([',', ';']).map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect();
    }
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
}

/// Message ids from `ids` (list or comma string) and/or `id`.
pub fn ids_param(params: &Json) -> Vec<String> {
    let mut ids = str_array(params.get("ids").unwrap_or(&Json::Null));
    match params.get("id") {
        Some(Json::String(s)) if !s.trim().is_empty() => ids.push(s.trim().to_string()),
        Some(Json::Number(n)) => ids.push(n.to_string()),
        _ => {}
    }
    ids.dedup();
    ids
}

/// `{ folder, id }` (or just an id) naming a cached message.
pub fn message_ref(v: Option<&Json>, default_folder: &str) -> Option<(String, String)> {
    match v? {
        Json::String(id) if !id.trim().is_empty() => Some((default_folder.to_string(), id.trim().to_string())),
        Json::Number(n) => Some((default_folder.to_string(), n.to_string())),
        Json::Object(o) => {
            let id = match o.get("id")? {
                Json::String(s) => s.trim().to_string(),
                Json::Number(n) => n.to_string(),
                _ => return None,
            };
            let folder = o.get("folder").and_then(|f| f.as_str()).filter(|f| !f.is_empty()).unwrap_or(default_folder);
            Some((cache::canon_folder(folder), id))
        }
        _ => None,
    }
}

/// The plain-text body of a reply the assistant prepares: its text, the
/// signature, then the quoted original.
pub fn reply_body(text: &str, signature: &str, quote: &str) -> String {
    let mut out = text.trim_end().to_string();
    if !signature.trim().is_empty() {
        out.push_str("\n\n-- \n");
        out.push_str(signature.trim_end());
    }
    if !quote.trim().is_empty() {
        out.push_str("\n\n");
        out.push_str(quote);
    }
    out
}

/// The changes since `since` and the INBOX unread of every account (memory
/// and the database, never IMAP): the widget and the window read it.
pub fn changes(db: &Db, uid: &str, since: Option<u64>) -> Result<Json, AppError> {
    sync::changes(db, uid, since)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_email_is_refused() {
        assert!(check_has_content("", "").is_err());
        assert!(check_has_content("  ", "\n").is_err());
        assert!(check_has_content("Report", "").is_ok());
        assert!(check_has_content("", "hello").is_ok());
    }

    #[test]
    fn reply_body_puts_text_signature_then_quote() {
        let b = reply_body("Thanks!\n", "Ann", "On Mon, Bob wrote:\n> hi");
        assert_eq!(b, "Thanks!\n\n-- \nAnn\n\nOn Mon, Bob wrote:\n> hi");
        assert_eq!(reply_body("Ok", "", ""), "Ok");
    }

    #[test]
    fn ids_accept_list_string_and_single_id() {
        assert_eq!(ids_param(&json!({ "ids": "1, 2" })), vec!["1", "2"]);
        assert_eq!(ids_param(&json!({ "ids": ["3"], "id": 4 })), vec!["3", "4"]);
        assert_eq!(wire_folder(Some("starred")), cache::STARRED);
        assert_eq!(wire_folder(None), "INBOX");
        assert_eq!(wire_folder(Some("inbox")), "INBOX");
    }

    #[test]
    fn message_refs_take_objects_and_bare_ids() {
        assert_eq!(message_ref(Some(&json!({ "folder": "Archive", "id": "7" })), "INBOX"), Some(("Archive".into(), "7".into())));
        assert_eq!(message_ref(Some(&json!(9)), "INBOX"), Some(("INBOX".into(), "9".into())));
        assert_eq!(message_ref(Some(&json!("")), "INBOX"), None);
    }

    #[test]
    fn accounts_take_presets_and_never_show_passwords() {
        let db = crate::cache::tests::test_db();
        let input = AccountInput { email: "ann@gmail.com".into(), provider: Some("gmail".into()), password: "secret".into(), ..Default::default() };
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let dir = std::env::temp_dir().join(format!("lite-mail-api-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        crate::crypto::set_key_file(dir.join("mail.key"));
        let j = rt.block_on(account_create(&db, "u", input, false)).unwrap();
        assert_eq!(j["imap_host"], "imap.gmail.com");
        assert_eq!(j["username"], "ann@gmail.com");
        assert!(j.get("password").is_none());
        let st = status(&db, "u").unwrap();
        assert_eq!(st["configured"], false);
        assert!(!st.to_string().contains("secret"));
        let id = j["id"].as_str().unwrap().to_string();
        let up = account_update(&db, "u", &id, AccountUpdate { label: Some("Home".into()), signature_text: Some("Ann".into()), ..Default::default() }).unwrap();
        assert_eq!(up["label"], "Home");
        assert_eq!(up["signature_text"], "Ann");
        account_delete(&db, "u", &id).unwrap();
        assert!(mail::list_accounts(&db, "u").unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
