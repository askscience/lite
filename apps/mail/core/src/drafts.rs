//! Compose drafts (ported by hand from LiteAura's host module: its plugin
//! context became `sync::db`): saved locally on every autosave, mirrored to the
//! account's Drafts folder with IMAP APPEND (debounced), reopened from
//! either place, and removed from both when the message is sent.
//!
//! Attachments are not part of a draft: they live in the compose window
//! until the message is sent.

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value as Json};
use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::as_text;

use crate::cache;
use crate::mail::{self, Account, Outgoing};
use crate::{session, sync};

/// A draft is mirrored to the server at most this often while being edited.
const REMOTE_DEBOUNCE: Duration = Duration::from_secs(20);

const COLS: &str = "id, account_id, to_json, cc_json, bcc_json, subject, body_text, body_html, in_reply_to, \
    references_hdr, reply_folder, reply_uid, imap_folder, imap_uid, updated_at";

/// What the window (or the assistant) saves.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct DraftInput {
    pub id: Option<String>,
    pub account_id: Option<String>,
    #[serde(default)]
    pub to: Vec<String>,
    #[serde(default)]
    pub cc: Vec<String>,
    #[serde(default)]
    pub bcc: Vec<String>,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub html: Option<String>,
    #[serde(default)]
    pub in_reply_to: Option<String>,
    #[serde(default)]
    pub references: Vec<String>,
    #[serde(default)]
    pub reply_folder: Option<String>,
    #[serde(default)]
    pub reply_uid: Option<String>,
    /// Push to the server now instead of after the debounce (compose closed).
    #[serde(default)]
    pub flush: bool,
}

fn arr(s: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(s).unwrap_or_default()
}

fn draft_json(r: &[Value]) -> Json {
    json!({
        "id": as_text(&r[0]),
        "account_id": as_text(&r[1]),
        "to": arr(&as_text(&r[2])),
        "cc": arr(&as_text(&r[3])),
        "bcc": arr(&as_text(&r[4])),
        "subject": as_text(&r[5]),
        "body": as_text(&r[6]),
        "html": as_text(&r[7]),
        "in_reply_to": as_text(&r[8]),
        "references": as_text(&r[9]).split_whitespace().collect::<Vec<_>>(),
        "reply_folder": as_text(&r[10]),
        "reply_uid": as_text(&r[11]),
        "imap_folder": as_text(&r[12]),
        "imap_uid": as_text(&r[13]),
        "updated_at": as_text(&r[14]),
    })
}

pub fn get(db: &Db, user_id: &str, id: &str) -> Result<Option<Json>, AppError> {
    let rows = db.query(
        &format!("SELECT {COLS} FROM mail_drafts WHERE id = ?1 AND user_id = ?2"),
        &[Value::text(id), Value::text(user_id)],
    )?;
    Ok(rows.first().map(|r| draft_json(r)))
}

pub fn list(db: &Db, user_id: &str, account_id: Option<&str>) -> Result<Vec<Json>, AppError> {
    let rows = match account_id {
        Some(a) => db.query(
            &format!("SELECT {COLS} FROM mail_drafts WHERE user_id = ?1 AND account_id = ?2 ORDER BY updated_at DESC"),
            &[Value::text(user_id), Value::text(a)],
        )?,
        None => db.query(
            &format!("SELECT {COLS} FROM mail_drafts WHERE user_id = ?1 ORDER BY updated_at DESC"),
            &[Value::text(user_id)],
        )?,
    };
    Ok(rows.iter().map(|r| draft_json(r)).collect())
}

/// Insert or update a draft locally; returns it.
pub fn save_local(db: &Db, user_id: &str, account_id: &str, d: &DraftInput) -> Result<Json, AppError> {
    let id = d.id.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    // An id that belongs to another user must not be overwritten.
    let owner = db.query("SELECT user_id FROM mail_drafts WHERE id = ?1", &[Value::text(&id)])?;
    if owner.first().map(|r| as_text(&r[0]) != user_id).unwrap_or(false) {
        return Err(AppError::NotFound("draft not found".into()));
    }
    db.execute(
        "INSERT INTO mail_drafts (id, user_id, account_id, to_json, cc_json, bcc_json, subject, body_text, body_html, \
         in_reply_to, references_hdr, reply_folder, reply_uid, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, datetime('now')) \
         ON CONFLICT(id) DO UPDATE SET account_id = excluded.account_id, to_json = excluded.to_json, \
         cc_json = excluded.cc_json, bcc_json = excluded.bcc_json, subject = excluded.subject, \
         body_text = excluded.body_text, body_html = excluded.body_html, in_reply_to = excluded.in_reply_to, \
         references_hdr = excluded.references_hdr, reply_folder = excluded.reply_folder, \
         reply_uid = excluded.reply_uid, updated_at = excluded.updated_at",
        &[
            Value::text(&id),
            Value::text(user_id),
            Value::text(account_id),
            Value::text(serde_json::to_string(&d.to).unwrap_or_else(|_| "[]".into())),
            Value::text(serde_json::to_string(&d.cc).unwrap_or_else(|_| "[]".into())),
            Value::text(serde_json::to_string(&d.bcc).unwrap_or_else(|_| "[]".into())),
            Value::text(&d.subject),
            Value::text(&d.body),
            Value::text(d.html.clone().unwrap_or_default()),
            Value::text(d.in_reply_to.clone().unwrap_or_default()),
            Value::text(d.references.join(" ")),
            Value::text(d.reply_folder.clone().unwrap_or_default()),
            Value::text(d.reply_uid.clone().unwrap_or_default()),
        ],
    )?;
    get(db, user_id, &id)?.ok_or_else(|| AppError::Internal("draft vanished".into()))
}

fn pending() -> &'static Mutex<HashSet<String>> {
    static P: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Save a draft and mirror it to the server: now with `flush`, otherwise
/// once per `REMOTE_DEBOUNCE` while edits keep coming.
pub async fn save(db: &Db, user_id: &str, a: &Account, d: DraftInput) -> Result<Json, AppError> {
    let saved = save_local(db, user_id, &a.id, &d)?;
    let id = saved["id"].as_str().unwrap_or("").to_string();
    if d.flush {
        if let Err(e) = push_remote(db, user_id, a, &id).await {
            tracing::warn!("mail: could not save the draft on the server: {e}");
        }
        return Ok(get(db, user_id, &id)?.unwrap_or(saved));
    }
    let fresh = pending().lock().map(|mut p| p.insert(id.clone())).unwrap_or(false);
    if fresh {
        let (user, acct, did) = (user_id.to_string(), a.clone(), id.clone());
        sync::spawn(async move {
            tokio::time::sleep(REMOTE_DEBOUNCE).await;
            if let Ok(mut p) = pending().lock() {
                p.remove(&did);
            }
            if let Some(db) = sync::shared_db() {
                if let Err(e) = push_remote(db, &user, &acct, &did).await {
                    tracing::warn!("mail: could not save the draft on the server: {e}");
                }
            }
        });
    }
    Ok(saved)
}

fn outgoing(d: &Json) -> Outgoing {
    let list = |k: &str| d[k].as_array().map(|a| a.iter().filter_map(Json::as_str).map(String::from).collect()).unwrap_or_default();
    Outgoing {
        to: list("to"),
        cc: list("cc"),
        bcc: list("bcc"),
        subject: d["subject"].as_str().unwrap_or("").to_string(),
        text: d["body"].as_str().unwrap_or("").to_string(),
        html: d["html"].as_str().filter(|s| !s.trim().is_empty()).map(String::from),
        attachments: Vec::new(),
        in_reply_to: d["in_reply_to"].as_str().filter(|s| !s.is_empty()).map(String::from),
        references: list("references"),
    }
}

/// APPEND the current version to the Drafts folder and drop the copy it
/// replaces. A no-op (Ok) when the account has no Drafts folder.
pub async fn push_remote(db: &Db, user_id: &str, a: &Account, id: &str) -> Result<(), AppError> {
    let Some(d) = get(db, user_id, id)? else { return Ok(()) };
    let Some(folder) = sync::role_folder(db, user_id, a, "\\Drafts").await? else { return Ok(()) };
    let raw = mail::build_raw(&a.email, &outgoing(&d), &mail::new_message_id(&a.email))?;
    let old_folder = d["imap_folder"].as_str().unwrap_or("").to_string();
    let old_uid: Option<u32> = d["imap_uid"].as_str().and_then(|s| s.parse().ok());
    let f = folder.clone();
    let new_uid = session::with_conn(user_id, a, move |c| {
        let uid = c.append(&f, &["\\Draft", "\\Seen"], raw)?;
        if let (Some(old), false) = (old_uid, old_folder.is_empty()) {
            if let Err(e) = c.expunge_uids(&old_folder, &[old]) {
                tracing::warn!("mail: could not remove the previous draft copy: {e}");
            }
        }
        Ok(uid)
    })
    .await?;
    if let Some(old) = old_uid {
        let prev = d["imap_folder"].as_str().unwrap_or("");
        if !prev.is_empty() {
            cache::delete_uids(db, user_id, &a.id, prev, &[old.to_string()])?;
        }
    }
    db.execute(
        "UPDATE mail_drafts SET imap_folder = ?3, imap_uid = ?4, remote_synced_at = datetime('now') WHERE id = ?1 AND user_id = ?2",
        &[
            Value::text(id),
            Value::text(user_id),
            Value::text(&folder),
            Value::text(new_uid.map(|u| u.to_string()).unwrap_or_default()),
        ],
    )?;
    sync::bump(user_id);
    // Show the new copy in the Drafts folder when it is cached.
    if cache::sync_state(db, user_id, &a.id, &folder)?.is_some() {
        let (user, acct) = (user_id.to_string(), a.clone());
        sync::spawn(async move {
            if let Some(db) = sync::shared_db() {
                let _ = sync::sync_folder(db, &user, acct, folder).await;
            }
        });
    }
    Ok(())
}

/// Delete a draft locally and its server copy (after a send, or discarded).
pub async fn remove(db: &Db, user_id: &str, a: &Account, id: &str) -> Result<bool, AppError> {
    let Some(d) = get(db, user_id, id)? else { return Ok(false) };
    if let Ok(mut p) = pending().lock() {
        p.remove(id);
    }
    db.execute("DELETE FROM mail_drafts WHERE id = ?1 AND user_id = ?2", &[Value::text(id), Value::text(user_id)])?;
    let folder = d["imap_folder"].as_str().unwrap_or("").to_string();
    if let Some(uid) = d["imap_uid"].as_str().and_then(|s| s.parse::<u32>().ok()) {
        if !folder.is_empty() {
            let f = folder.clone();
            if let Err(e) = session::with_conn(user_id, a, move |c| c.expunge_uids(&f, &[uid])).await {
                tracing::warn!("mail: could not remove the draft from the server: {e}");
            }
            cache::delete_uids(db, user_id, &a.id, &folder, &[uid.to_string()])?;
        }
    }
    sync::bump(user_id);
    Ok(true)
}

/// Reopen a message from the Drafts folder for editing: the local draft
/// that mirrors it, or a new local draft made from it (which will replace
/// the server copy on its next save).
pub async fn open_message(db: &Db, user_id: &str, a: &Account, folder: &str, uid: &str) -> Result<Json, AppError> {
    let folder = cache::canon_folder(folder);
    let rows = db.query(
        &format!("SELECT {COLS} FROM mail_drafts WHERE user_id = ?1 AND account_id = ?2 AND imap_folder = ?3 AND imap_uid = ?4"),
        &[Value::text(user_id), Value::text(&a.id), Value::text(&folder), Value::text(uid)],
    )?;
    if let Some(r) = rows.first() {
        return Ok(draft_json(r));
    }
    let msg = crate::compose::load_message(db, user_id, a, &folder, uid).await?;
    let list = |k: &str| msg[k].as_array().map(|v| v.iter().filter_map(Json::as_str).map(String::from).collect()).unwrap_or_default();
    let input = DraftInput {
        to: list("to"),
        cc: list("cc"),
        subject: msg["subject"].as_str().unwrap_or("").to_string(),
        body: msg["text"].as_str().unwrap_or("").to_string(),
        html: msg["html"].as_str().filter(|s| !s.is_empty()).map(String::from),
        in_reply_to: msg["in_reply_to"].as_str().filter(|s| !s.is_empty()).map(String::from),
        references: list("references"),
        ..Default::default()
    };
    let saved = save_local(db, user_id, &a.id, &input)?;
    let id = saved["id"].as_str().unwrap_or("").to_string();
    db.execute(
        "UPDATE mail_drafts SET imap_folder = ?3, imap_uid = ?4 WHERE id = ?1 AND user_id = ?2",
        &[Value::text(&id), Value::text(user_id), Value::text(&folder), Value::text(uid)],
    )?;
    get(db, user_id, &id)?.ok_or_else(|| AppError::Internal("draft vanished".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drafts_save_update_list_and_stay_per_user() {
        let db = crate::cache::tests::test_db();
        let input = DraftInput {
            to: vec!["ann@x.com".into()],
            subject: "Hello".into(),
            body: "first".into(),
            in_reply_to: Some("p@x".into()),
            references: vec!["r@x".into(), "p@x".into()],
            ..Default::default()
        };
        let d = save_local(&db, "u1", "acct", &input).unwrap();
        let id = d["id"].as_str().unwrap().to_string();
        assert_eq!(d["references"], json!(["r@x", "p@x"]));
        let again = save_local(&db, "u1", "acct", &DraftInput { id: Some(id.clone()), body: "second".into(), ..input.clone() }).unwrap();
        assert_eq!(again["body"], "second");
        assert_eq!(list(&db, "u1", Some("acct")).unwrap().len(), 1);
        // Another user can neither see nor overwrite it.
        assert!(get(&db, "u2", &id).unwrap().is_none());
        assert!(save_local(&db, "u2", "acct", &DraftInput { id: Some(id.clone()), ..Default::default() }).is_err());
        let out = outgoing(&again);
        assert_eq!(out.in_reply_to.as_deref(), Some("p@x"));
        assert_eq!(out.to, vec!["ann@x.com"]);
    }
}
