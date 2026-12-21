//! Local mail cache — persists envelopes + parsed bodies so the AI and the
//! window read mail from SQLite instead of re-fetching from IMAP every request.
//!
//! Rows are keyed by `account_id:folder:uid` (the IMAP UID). The AI-facing
//! JSON shapes mirror what the live `mail.rs` parser returns, so the tools and
//! the window parse one shape whether a message came from the cache or not.
//!
//! Also here: the account's folder list (`mail_folders`), the incremental
//! sync checkpoint (`mail_sync_state`), signatures and the FTS5 search.

use std::collections::HashSet;
use std::sync::Mutex;

use serde_json::{json, Value as Json};
use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::{as_opt_text, as_text};

/// Upper bound on how many messages one folder sync will backfill.
pub const MAX_SYNC: usize = 300;
/// Rows per list page.
pub const PAGE_SIZE: usize = 60;

/// Pseudo-folder name for "starred in any folder". It starts with a control
/// character, which real mailbox names never use.
pub const STARRED: &str = "\u{1}starred";

fn as_i64(v: &Value) -> i64 {
    match v {
        Value::Int(n) => *n,
        Value::Text(s) => s.parse().unwrap_or(0),
        _ => 0,
    }
}
fn parse_json_array(s: &str) -> Json {
    serde_json::from_str::<Json>(s).unwrap_or_else(|_| json!([]))
}

/// Turn a stored `[{name, email}, ...]` JSON array into a `["Name <email>", ...]`
/// list, matching the shape the live message parser produced for `from`/`to`/`cc`.
fn display_list(json_arr: &Json) -> Vec<String> {
    json_arr
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|o| {
                    let name = o.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    let email = o.get("email").and_then(|v| v.as_str()).unwrap_or("");
                    match (name.is_empty(), email.is_empty()) {
                        (false, false) => Some(format!("{name} <{email}>")),
                        (false, true) => Some(name.to_string()),
                        (true, false) => Some(email.to_string()),
                        (true, true) => None,
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

fn msg_id(account_id: &str, folder: &str, uid: &str) -> String {
    format!("{account_id}:{folder}:{uid}")
}

/// INBOX is case-insensitive per RFC 3501, but the cache keys messages by the
/// exact folder string (it is part of the primary key). "Inbox" and "INBOX"
/// used to become two rows for the same mailbox — with the downloaded bodies
/// landing in whichever spelling a given sync happened to use — so the other
/// spelling kept serving envelope-only rows. Fold every inbox spelling to the
/// canonical form before touching the cache.
pub fn canon_folder(folder: &str) -> String {
    if folder.eq_ignore_ascii_case("inbox") {
        "INBOX".into()
    } else {
        folder.to_string()
    }
}

/// True when a reconstructed cached message actually carries a body. An
/// envelope-only row (cached before bodies were stored, or one whose body fetch
/// failed) has neither `text` nor `html` and must be refetched instead of being
/// rendered as "(empty message)".
pub fn has_body(msg: &Json) -> bool {
    ["text", "html"].iter().any(|k| {
        msg.get(*k)
            .and_then(|v| v.as_str())
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
    })
}

/// Serialise multi-statement cache writes: one transaction at a time on the
/// shared connection (a nested BEGIN would fail).
static BATCH: Mutex<()> = Mutex::new(());

/// Run `f` inside one transaction (many row writes, one commit). `f` must
/// not await: nothing else may write on the connection in between.
pub fn batch<T>(db: &Db, f: impl FnOnce() -> Result<T, AppError>) -> Result<T, AppError> {
    let _guard = BATCH.lock().unwrap_or_else(|e| e.into_inner());
    db.execute("BEGIN IMMEDIATE", &[])?;
    match f() {
        Ok(v) => {
            db.execute("COMMIT", &[])?;
            Ok(v)
        }
        Err(e) => {
            let _ = db.execute("ROLLBACK", &[]);
            Err(e)
        }
    }
}

fn lower_ids(v: Option<&Json>) -> Vec<String> {
    match v {
        Some(Json::Array(a)) => a.iter().filter_map(|x| x.as_str()).map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()).collect(),
        Some(Json::String(s)) => s.split_whitespace().map(|x| x.to_ascii_lowercase()).collect(),
        _ => Vec::new(),
    }
}

/// The conversation a message belongs to: the first Message-ID of its
/// `References` (the thread root), else its parent's thread (`In-Reply-To`),
/// else its own Message-ID. Ids are compared lower-cased.
pub fn thread_root(db: &Db, user_id: &str, account_id: &str, message_id: &str, in_reply_to: &str, references: &[String]) -> String {
    if let Some(root) = references.first() {
        return root.to_ascii_lowercase();
    }
    let parent = in_reply_to.trim().to_ascii_lowercase();
    if !parent.is_empty() {
        let found = db
            .query(
                "SELECT thread_id FROM mail_messages WHERE user_id = ?1 AND account_id = ?2 \
                 AND lower(message_id) = ?3 AND thread_id != '' LIMIT 1",
                &[Value::text(user_id), Value::text(account_id), Value::text(&parent)],
            )
            .ok()
            .and_then(|rows| rows.into_iter().next())
            .map(|r| as_text(&r[0]));
        return found.unwrap_or(parent);
    }
    message_id.trim().to_ascii_lowercase()
}

/// Insert or update one cached message. `row` carries the merged fields:
/// uid, message_id, in_reply_to, references, subject, from_addr, to_addr,
/// cc_addr, from_json, to_json, cc_json, reply_to_json, sent_at, text, html,
/// attachments, seen, flagged, answered, has_attachment, size.
///
/// Always `ON CONFLICT DO UPDATE`, never `INSERT OR REPLACE`: a REPLACE
/// deletes the old row without firing the FTS delete trigger.
pub fn upsert(db: &Db, user_id: &str, account_id: &str, folder: &str, row: &Json) -> Result<(), AppError> {
    let uid = row.get("uid").and_then(|v| v.as_str()).unwrap_or("");
    if uid.is_empty() {
        return Ok(());
    }
    let folder = canon_folder(folder);
    let id = msg_id(account_id, &folder, uid);
    let s = |k: &str| row.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let j = |k: &str| row.get(k).map(|v| if v.is_null() { "[]".to_string() } else { v.to_string() }).unwrap_or_else(|| "[]".into());
    let b = |k: &str| row.get(k).and_then(|v| v.as_bool()).unwrap_or(false) as i64;
    let message_id = s("message_id");
    let in_reply_to = s("in_reply_to").to_ascii_lowercase();
    let references = lower_ids(row.get("references"));
    let thread_id = thread_root(db, user_id, account_id, &message_id, &in_reply_to, &references);
    let size = row.get("size").and_then(|v| v.as_i64()).unwrap_or(0);

    db.execute(
        "INSERT INTO mail_messages \
         (id, user_id, account_id, folder, uid, uid_num, message_id, in_reply_to, references_hdr, thread_id, \
          subject, from_addr, to_addr, cc_addr, from_json, to_json, cc_json, reply_to_json, sent_at, \
          body_text, body_html, attachments_json, seen, flagged, answered, has_attachment, size, fetched_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, \
                 ?23, ?24, ?25, ?26, ?27, datetime('now'), datetime('now')) \
         ON CONFLICT(id) DO UPDATE SET \
          uid_num = excluded.uid_num, message_id = excluded.message_id, in_reply_to = excluded.in_reply_to, \
          references_hdr = excluded.references_hdr, thread_id = excluded.thread_id, subject = excluded.subject, \
          from_addr = excluded.from_addr, to_addr = excluded.to_addr, cc_addr = excluded.cc_addr, \
          from_json = excluded.from_json, to_json = excluded.to_json, cc_json = excluded.cc_json, \
          reply_to_json = excluded.reply_to_json, sent_at = excluded.sent_at, body_text = excluded.body_text, \
          body_html = excluded.body_html, attachments_json = excluded.attachments_json, seen = excluded.seen, \
          flagged = excluded.flagged, answered = excluded.answered, has_attachment = excluded.has_attachment, \
          size = excluded.size, updated_at = datetime('now')",
        &[
            Value::text(&id),
            Value::text(user_id),
            Value::text(account_id),
            Value::text(&folder),
            Value::text(uid),
            Value::Int(uid.parse::<i64>().unwrap_or(0)),
            Value::text(&message_id),
            Value::text(&in_reply_to),
            Value::text(references.join(" ")),
            Value::text(&thread_id),
            Value::text(s("subject")),
            Value::text(s("from_addr")),
            Value::text(s("to_addr")),
            Value::text(s("cc_addr")),
            Value::text(j("from_json")),
            Value::text(j("to_json")),
            Value::text(j("cc_json")),
            Value::text(j("reply_to_json")),
            Value::text(s("sent_at")),
            Value::text(s("text")),
            Value::text(s("html")),
            Value::text(j("attachments")),
            Value::Int(b("seen")),
            Value::Int(b("flagged")),
            Value::Int(b("answered")),
            Value::Int(b("has_attachment")),
            Value::Int(size),
        ],
    )?;
    Ok(())
}

/// The cache row for a parsed message (`mail::parse_message` shape) plus
/// the server's flags and size.
pub fn row_from_parsed(uid: &str, msg: &Json, seen: bool, flagged: bool, answered: bool, size: i64) -> Json {
    let join = |key: &str| -> String {
        msg.get(key)
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", "))
            .unwrap_or_default()
    };
    let has_attachment = msg
        .get("attachments")
        .and_then(|v| v.as_array())
        .map(|a| !a.is_empty())
        .unwrap_or(false);
    json!({
        "uid": uid,
        "message_id": msg.get("message_id").and_then(|v| v.as_str()).unwrap_or(""),
        "in_reply_to": msg.get("in_reply_to").and_then(|v| v.as_str()).unwrap_or(""),
        "references": msg.get("references").cloned().unwrap_or_else(|| json!([])),
        "subject": msg.get("subject").and_then(|v| v.as_str()).unwrap_or(""),
        "from_addr": join("from"),
        "to_addr": join("to"),
        "cc_addr": join("cc"),
        "from_json": msg.get("from_addresses").cloned().unwrap_or_else(|| json!([])),
        "to_json": msg.get("to_addresses").cloned().unwrap_or_else(|| json!([])),
        "cc_json": msg.get("cc_addresses").cloned().unwrap_or_else(|| json!([])),
        "reply_to_json": msg.get("reply_to_addresses").cloned().unwrap_or_else(|| json!([])),
        "sent_at": msg.get("date").and_then(|v| v.as_str()).unwrap_or(""),
        "text": msg.get("text").and_then(|v| v.as_str()).unwrap_or(""),
        "html": msg.get("html").and_then(|v| v.as_str()).unwrap_or(""),
        "attachments": msg.get("attachments").cloned().unwrap_or_else(|| json!([])),
        "seen": seen,
        "flagged": flagged,
        "answered": answered,
        "has_attachment": has_attachment,
        "size": size,
    })
}

/// Cache a single message from a live parse (`parse_message` shape). Used as a
/// fallback when a requested id isn't in the cache yet: fetch once, store it.
/// Flags already cached for the row are kept.
pub fn upsert_message(db: &Db, user_id: &str, account_id: &str, folder: &str, uid: &str, msg: &Json) -> Result<(), AppError> {
    let flags = flags_of(db, user_id, account_id, folder, uid)?.unwrap_or((false, false, false));
    let row = row_from_parsed(uid, msg, flags.0, flags.1, flags.2, 0);
    upsert(db, user_id, account_id, folder, &row)?;
    crate::search::refresh(db, user_id, account_id, folder, &[uid.to_string()]);
    Ok(())
}

/// (seen, flagged, answered) of a cached row.
pub fn flags_of(db: &Db, user_id: &str, account_id: &str, folder: &str, uid: &str) -> Result<Option<(bool, bool, bool)>, AppError> {
    let rows = db.query(
        "SELECT seen, flagged, answered FROM mail_messages WHERE user_id = ?1 AND account_id = ?2 AND folder = ?3 AND uid = ?4",
        &[Value::text(user_id), Value::text(account_id), Value::text(canon_folder(folder)), Value::text(uid)],
    )?;
    Ok(rows.first().map(|r| (as_i64(&r[0]) != 0, as_i64(&r[1]) != 0, as_i64(&r[2]) != 0)))
}

/// UIDs already cached for one account + folder (scoped to the user like
/// every other cache query).
pub fn cached_uids(db: &Db, user_id: &str, account_id: &str, folder: &str) -> Result<HashSet<String>, AppError> {
    let folder = canon_folder(folder);
    let rows = db.query(
        "SELECT uid FROM mail_messages WHERE user_id = ?1 AND account_id = ?2 AND folder = ?3",
        &[Value::text(user_id), Value::text(account_id), Value::text(&folder)],
    )?;
    Ok(rows.into_iter().filter_map(|r| r.into_iter().next().map(|v| as_text(&v))).collect())
}

/// Cached UIDs as numbers, ascending.
pub fn cached_uid_nums(db: &Db, user_id: &str, account_id: &str, folder: &str) -> Result<Vec<u32>, AppError> {
    let mut v: Vec<u32> = cached_uids(db, user_id, account_id, folder)?
        .into_iter()
        .filter_map(|u| u.parse().ok())
        .collect();
    v.sort_unstable();
    Ok(v)
}

/// UIDs already cached for one account + folder whose row has NO body at all.
/// These are the stale envelope-only rows a sync must repair: the cache hit
/// used to satisfy `get()`, so the message rendered as "(empty message)" and
/// was never refetched. Messages too large to download (cached from their
/// headers only) are not retried on every sync.
pub fn uids_missing_body(db: &Db, user_id: &str, account_id: &str, folder: &str) -> Result<HashSet<String>, AppError> {
    let folder = canon_folder(folder);
    let rows = db.query(
        "SELECT uid FROM mail_messages \
         WHERE user_id = ?1 AND account_id = ?2 AND folder = ?3 \
           AND IFNULL(body_text, '') = '' AND IFNULL(body_html, '') = '' \
           AND size <= ?4",
        &[Value::text(user_id), Value::text(account_id), Value::text(&folder), Value::Int(crate::mail::MAX_MESSAGE_BYTES as i64)],
    )?;
    Ok(rows.into_iter().filter_map(|r| r.into_iter().next().map(|v| as_text(&v))).collect())
}

/// Refresh the server flags of an already-cached message (body untouched).
#[allow(clippy::too_many_arguments)]
pub fn update_flags(db: &Db, user_id: &str, account_id: &str, folder: &str, uid: &str, seen: bool, flagged: bool, answered: bool) -> Result<usize, AppError> {
    db.execute(
        "UPDATE mail_messages SET seen = ?4, flagged = ?5, answered = ?6 \
         WHERE user_id = ?1 AND account_id = ?2 AND folder = ?3 AND uid = ?7 \
           AND (seen != ?4 OR flagged != ?5 OR answered != ?6)",
        &[
            Value::text(user_id),
            Value::text(account_id),
            Value::text(canon_folder(folder)),
            Value::Int(seen as i64),
            Value::Int(flagged as i64),
            Value::Int(answered as i64),
            Value::text(uid),
        ],
    )
}

/// Set one flag column (`seen`, `flagged`, `answered`) on cached messages
/// without an IMAP round-trip (the window sees the change at once).
pub fn set_flag(db: &Db, user_id: &str, account_id: &str, folder: &str, ids: &[String], column: &str, on: bool) -> Result<(), AppError> {
    if !matches!(column, "seen" | "flagged" | "answered") {
        return Err(AppError::BadRequest(format!("unknown flag {column}")));
    }
    let folder = canon_folder(folder);
    for id in ids {
        db.execute(
            &format!("UPDATE mail_messages SET {column} = ?4 WHERE user_id = ?1 AND account_id = ?2 AND folder = ?3 AND uid = ?5"),
            &[Value::text(user_id), Value::text(account_id), Value::text(&folder), Value::Int(on as i64), Value::text(id)],
        )?;
    }
    Ok(())
}

/// Back-compat wrapper used by older call sites.
pub fn mark_seen(db: &Db, user_id: &str, account_id: &str, folder: &str, ids: &[String], seen: bool) -> Result<(), AppError> {
    set_flag(db, user_id, account_id, folder, ids, "seen", seen)
}

/// Drop cached rows (moved, deleted or expunged on the server).
pub fn delete_uids(db: &Db, user_id: &str, account_id: &str, folder: &str, uids: &[String]) -> Result<usize, AppError> {
    let folder = canon_folder(folder);
    let mut n = 0;
    for uid in uids {
        n += db.execute(
            "DELETE FROM mail_messages WHERE user_id = ?1 AND account_id = ?2 AND folder = ?3 AND uid = ?4",
            &[Value::text(user_id), Value::text(account_id), Value::text(&folder), Value::text(uid)],
        )?;
    }
    crate::search::gone(user_id, uids.iter().map(|u| crate::search::key(account_id, &folder, u)).collect());
    Ok(n)
}

/// Forget a whole folder (its UIDVALIDITY changed: every UID is void).
/// The search index is the caller's job (`sync::sync_folder` sends what was
/// dropped and not fetched again, so a remove never races a put).
pub fn purge_folder(db: &Db, user_id: &str, account_id: &str, folder: &str) -> Result<usize, AppError> {
    db.execute(
        "DELETE FROM mail_messages WHERE user_id = ?1 AND account_id = ?2 AND folder = ?3",
        &[Value::text(user_id), Value::text(account_id), Value::text(canon_folder(folder))],
    )
}

const ENVELOPE_COLS: &str = "uid, subject, from_addr, from_json, sent_at, size, seen, has_attachment, flagged, answered, \
    folder, thread_id, substr(replace(replace(body_text, char(13), ' '), char(10), ' '), 1, 160)";

/// `ENVELOPE_COLS` qualified for a join with the `m` alias.
const ENVELOPE_COLS_M: &str = "m.uid, m.subject, m.from_addr, m.from_json, m.sent_at, m.size, m.seen, m.has_attachment, \
    m.flagged, m.answered, m.folder, m.thread_id, substr(replace(replace(m.body_text, char(13), ' '), char(10), ' '), 1, 160)";

fn envelope_from_row(r: &[Value]) -> Json {
    let snippet: String = as_text(&r[12]).split_whitespace().collect::<Vec<_>>().join(" ");
    json!({
        "id": as_text(&r[0]),
        "subject": as_text(&r[1]),
        "from": as_text(&r[2]),
        "from_addresses": parse_json_array(&as_text(&r[3])),
        "date": as_opt_text(&r[4]).filter(|s| !s.is_empty()),
        "size": as_i64(&r[5]),
        "seen": as_i64(&r[6]) != 0,
        "has_attachment": as_i64(&r[7]) != 0,
        "flagged": as_i64(&r[8]) != 0,
        "answered": as_i64(&r[9]) != 0,
        "folder": as_text(&r[10]),
        "thread_id": as_text(&r[11]),
        "snippet": snippet,
    })
}

/// Which messages a list shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Unread,
    Flagged,
}

impl Filter {
    pub fn parse(s: Option<&str>) -> Self {
        match s.unwrap_or("").to_ascii_lowercase().as_str() {
            "unread" | "unseen" => Filter::Unread,
            "flagged" | "starred" | "star" => Filter::Flagged,
            _ => Filter::All,
        }
    }
    fn sql(self) -> &'static str {
        match self {
            Filter::All => "",
            Filter::Unread => " AND seen = 0",
            Filter::Flagged => " AND flagged = 1",
        }
    }
}

/// The folder clause: one folder, or every folder for the starred view.
fn folder_clause(folder: &str) -> (&'static str, Option<String>) {
    if folder == STARRED {
        (" AND flagged = 1", None)
    } else {
        (" AND folder = ?3", Some(canon_folder(folder)))
    }
}

/// List cached envelopes for one account + folder (newest first).
pub fn list(db: &Db, user_id: &str, account_id: &str, folder: &str, limit: usize, offset: usize) -> Result<Vec<Json>, AppError> {
    list_filtered(db, user_id, account_id, folder, Filter::All, limit, offset)
}

pub fn list_filtered(db: &Db, user_id: &str, account_id: &str, folder: &str, filter: Filter, limit: usize, offset: usize) -> Result<Vec<Json>, AppError> {
    let (clause, folder_param) = folder_clause(folder);
    let mut params = vec![Value::text(user_id), Value::text(account_id)];
    let (lidx, oidx) = if let Some(f) = folder_param {
        params.push(Value::text(f));
        (4, 5)
    } else {
        (3, 4)
    };
    params.push(Value::Int(limit as i64));
    params.push(Value::Int(offset as i64));
    let sql = format!(
        "SELECT {ENVELOPE_COLS} FROM mail_messages WHERE user_id = ?1 AND account_id = ?2{clause}{} \
         ORDER BY sent_at DESC LIMIT ?{lidx} OFFSET ?{oidx}",
        filter.sql()
    );
    Ok(db.query(&sql, &params)?.iter().map(|r| envelope_from_row(r)).collect())
}

/// How many cached messages a (filtered) list has.
pub fn count_filtered(db: &Db, user_id: &str, account_id: &str, folder: &str, filter: Filter) -> Result<i64, AppError> {
    let (clause, folder_param) = folder_clause(folder);
    let mut params = vec![Value::text(user_id), Value::text(account_id)];
    if let Some(f) = folder_param {
        params.push(Value::text(f));
    }
    let sql = format!("SELECT COUNT(*) FROM mail_messages WHERE user_id = ?1 AND account_id = ?2{clause}{}", filter.sql());
    Ok(db.query(&sql, &params)?.first().map(|r| as_i64(&r[0])).unwrap_or(0))
}

/// Conversation view of a folder: one row per thread (its newest message in
/// the folder), with `thread_count`, `thread_unread` and `thread_flagged`.
pub fn list_threads(db: &Db, user_id: &str, account_id: &str, folder: &str, filter: Filter, limit: usize, offset: usize) -> Result<Vec<Json>, AppError> {
    let (clause, folder_param) = folder_clause(folder);
    let mut params = vec![Value::text(user_id), Value::text(account_id)];
    let (lidx, oidx) = if let Some(f) = folder_param {
        params.push(Value::text(f));
        (4, 5)
    } else {
        (3, 4)
    };
    params.push(Value::Int(limit as i64));
    params.push(Value::Int(offset as i64));
    let having = match filter {
        Filter::All => "",
        Filter::Unread => " AND thread_unread > 0",
        Filter::Flagged => " AND thread_flagged > 0",
    };
    let sql = format!(
        "WITH base AS ( \
           SELECT *, CASE WHEN thread_id != '' THEN thread_id ELSE id END AS tid \
           FROM mail_messages WHERE user_id = ?1 AND account_id = ?2{clause} \
         ), ranked AS ( \
           SELECT *, ROW_NUMBER() OVER (PARTITION BY tid ORDER BY sent_at DESC) AS rn, \
                  COUNT(*) OVER (PARTITION BY tid) AS thread_count, \
                  SUM(CASE WHEN seen = 0 THEN 1 ELSE 0 END) OVER (PARTITION BY tid) AS thread_unread, \
                  MAX(flagged) OVER (PARTITION BY tid) AS thread_flagged \
           FROM base \
         ) \
         SELECT {ENVELOPE_COLS}, thread_count, thread_unread, thread_flagged FROM ranked \
         WHERE rn = 1{having} ORDER BY sent_at DESC LIMIT ?{lidx} OFFSET ?{oidx}"
    );
    Ok(db
        .query(&sql, &params)?
        .iter()
        .map(|r| {
            let mut e = envelope_from_row(r);
            e["thread_count"] = json!(as_i64(&r[13]));
            e["thread_unread"] = json!(as_i64(&r[14]));
            e["thread_flagged"] = json!(as_i64(&r[15]) != 0);
            e
        })
        .collect())
}

/// Number of threads in a (filtered) folder, for the conversation view.
pub fn count_threads(db: &Db, user_id: &str, account_id: &str, folder: &str, filter: Filter) -> Result<i64, AppError> {
    let (clause, folder_param) = folder_clause(folder);
    let mut params = vec![Value::text(user_id), Value::text(account_id)];
    if let Some(f) = folder_param {
        params.push(Value::text(f));
    }
    let having = match filter {
        Filter::All => "",
        Filter::Unread => " HAVING SUM(CASE WHEN seen = 0 THEN 1 ELSE 0 END) > 0",
        Filter::Flagged => " HAVING MAX(flagged) > 0",
    };
    let sql = format!(
        "SELECT COUNT(*) FROM (SELECT 1 FROM mail_messages WHERE user_id = ?1 AND account_id = ?2{clause} \
         GROUP BY CASE WHEN thread_id != '' THEN thread_id ELSE id END{having})"
    );
    Ok(db.query(&sql, &params)?.first().map(|r| as_i64(&r[0])).unwrap_or(0))
}

const FULL_COLS: &str = "uid, message_id, subject, from_json, to_json, cc_json, sent_at, body_text, body_html, \
    attachments_json, seen, flagged, answered, in_reply_to, references_hdr, thread_id, reply_to_json, folder";

fn full_from_row(r: &[Value]) -> Json {
    let from_json = parse_json_array(&as_text(&r[3]));
    let to_json = parse_json_array(&as_text(&r[4]));
    let cc_json = parse_json_array(&as_text(&r[5]));
    let references: Vec<String> = as_text(&r[14]).split_whitespace().map(String::from).collect();
    json!({
        "id": as_text(&r[0]),
        "subject": as_text(&r[2]),
        "from": display_list(&from_json),
        "to": display_list(&to_json),
        "cc": display_list(&cc_json),
        "from_addresses": from_json,
        "to_addresses": to_json,
        "cc_addresses": cc_json,
        "reply_to_addresses": parse_json_array(&as_text(&r[16])),
        "date": as_opt_text(&r[6]).filter(|s| !s.is_empty()),
        "message_id": as_opt_text(&r[1]).filter(|s| !s.is_empty()),
        "text": as_text(&r[7]),
        "html": as_text(&r[8]),
        "attachments": parse_json_array(&as_text(&r[9])),
        "seen": as_i64(&r[10]) != 0,
        "flagged": as_i64(&r[11]) != 0,
        "answered": as_i64(&r[12]) != 0,
        "in_reply_to": as_text(&r[13]),
        "references": references,
        "thread_id": as_text(&r[15]),
        "folder": as_text(&r[17]),
    })
}

/// Fetch one full cached message by UID, reconstructed to the live-parser shape.
pub fn get(db: &Db, user_id: &str, account_id: &str, folder: &str, uid: &str) -> Result<Option<Json>, AppError> {
    let rows = db.query(
        &format!("SELECT {FULL_COLS} FROM mail_messages WHERE user_id = ?1 AND account_id = ?2 AND folder = ?3 AND uid = ?4"),
        &[Value::text(user_id), Value::text(account_id), Value::text(canon_folder(folder)), Value::text(uid)],
    )?;
    Ok(rows.first().map(|r| full_from_row(r)))
}

/// Every cached message of a conversation, in any folder, oldest first.
/// The same message cached in two folders (Gmail's All Mail) appears once.
pub fn thread_messages(db: &Db, user_id: &str, account_id: &str, thread_id: &str) -> Result<Vec<Json>, AppError> {
    let rows = db.query(
        &format!(
            "SELECT {FULL_COLS} FROM mail_messages WHERE user_id = ?1 AND account_id = ?2 AND thread_id = ?3 \
             ORDER BY sent_at ASC, CASE WHEN folder = 'INBOX' THEN 0 ELSE 1 END"
        ),
        &[Value::text(user_id), Value::text(account_id), Value::text(thread_id)],
    )?;
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for r in rows {
        let m = full_from_row(&r);
        let key = m["message_id"].as_str().map(|s| s.to_ascii_lowercase());
        if let Some(k) = key {
            if !seen_ids.insert(k) {
                continue;
            }
        }
        out.push(m);
    }
    Ok(out)
}

/// FTS5 query for free text: each word becomes a prefix term (`"word"*`),
/// all must match. `from:`, `to:` and `subject:` narrow a word to a column.
/// Quotes inside words are dropped, so user input can't break the syntax.
pub fn fts_query(input: &str) -> String {
    let mut terms: Vec<String> = Vec::new();
    for raw in input.split_whitespace() {
        let (column, word) = match raw.split_once(':') {
            Some((c, w)) if !w.is_empty() => match c.to_ascii_lowercase().as_str() {
                "from" => (Some("from_addr"), w),
                "to" => (Some("to_addr"), w),
                "cc" => (Some("cc_addr"), w),
                "subject" => (Some("subject"), w),
                _ => (None, raw),
            },
            _ => (None, raw),
        };
        let clean: String = word.chars().filter(|c| *c != '"').collect();
        // Tokens the tokenizer would drop (pure punctuation) match nothing.
        if !clean.chars().any(|c| c.is_alphanumeric()) {
            continue;
        }
        let term = format!("\"{clean}\"*");
        terms.push(match column {
            Some(c) => format!("{c} : {term}"),
            None => term,
        });
    }
    terms.join(" ")
}

/// Full-text search over the local cache (subject / from / to / cc / body),
/// FTS5 when the index exists, a LIKE scan otherwise. `folder` restricts to
/// one folder; `account_id` to one account.
pub fn search(db: &Db, user_id: &str, account_id: Option<&str>, folder: Option<&str>, query: &str, limit: usize) -> Result<Vec<Json>, AppError> {
    let q = fts_query(query);
    if q.is_empty() {
        return Ok(Vec::new());
    }
    match search_fts(db, user_id, account_id, folder, &q, limit) {
        Ok(rows) => Ok(rows),
        Err(e) => {
            tracing::debug!("mail: FTS search unavailable, falling back to LIKE: {e}");
            search_like(db, user_id, account_id, folder, query, limit)
        }
    }
}

fn scope_params(user_id: &str, account_id: Option<&str>, folder: Option<&str>, first: Value) -> (String, Vec<Value>) {
    let mut params = vec![first, Value::text(user_id)];
    let mut sql = String::from(" AND m.user_id = ?2");
    if let Some(a) = account_id {
        params.push(Value::text(a));
        sql.push_str(&format!(" AND m.account_id = ?{}", params.len()));
    }
    if let Some(f) = folder {
        params.push(Value::text(canon_folder(f)));
        sql.push_str(&format!(" AND m.folder = ?{}", params.len()));
    }
    (sql, params)
}

fn search_fts(db: &Db, user_id: &str, account_id: Option<&str>, folder: Option<&str>, q: &str, limit: usize) -> Result<Vec<Json>, AppError> {
    let (scope, mut params) = scope_params(user_id, account_id, folder, Value::text(q));
    params.push(Value::Int(limit as i64));
    let sql = format!(
        "SELECT {ENVELOPE_COLS_M} FROM mail_fts JOIN mail_messages m ON m.rowid = mail_fts.rowid \
         WHERE mail_fts MATCH ?1{scope} ORDER BY m.sent_at DESC LIMIT ?{}",
        params.len()
    );
    Ok(db.query(&sql, &params)?.iter().map(|r| envelope_from_row(r)).collect())
}

fn search_like(db: &Db, user_id: &str, account_id: Option<&str>, folder: Option<&str>, query: &str, limit: usize) -> Result<Vec<Json>, AppError> {
    let like = format!("%{}%", query.to_lowercase());
    let (scope, mut params) = scope_params(user_id, account_id, folder, Value::text(like));
    params.push(Value::Int(limit as i64));
    let sql = format!(
        "SELECT {ENVELOPE_COLS} FROM mail_messages m WHERE (lower(subject) LIKE ?1 OR lower(from_addr) LIKE ?1 \
         OR lower(to_addr) LIKE ?1 OR lower(body_text) LIKE ?1){scope} ORDER BY sent_at DESC LIMIT ?{}",
        params.len()
    );
    Ok(db.query(&sql, &params)?.iter().map(|r| envelope_from_row(r)).collect())
}

/// True when the folder was synced within the last `max_age_secs`. Lets the
/// list/search backfill skip folders it just synced instead of hitting IMAP
/// on every call.
pub fn synced_recently(db: &Db, user_id: &str, account_id: &str, folder: &str, max_age_secs: i64) -> Result<bool, AppError> {
    let folder = canon_folder(folder);
    let rows = db.query(
        "SELECT COUNT(*) FROM mail_sync_state \
         WHERE user_id = ?1 AND account_id = ?2 AND folder = ?3 \
           AND datetime(last_synced_at) >= datetime('now', ?4)",
        &[
            Value::text(user_id),
            Value::text(account_id),
            Value::text(&folder),
            Value::text(format!("-{max_age_secs} seconds")),
        ],
    )?;
    Ok(rows.first().map(|r| as_i64(&r[0])).unwrap_or(0) > 0)
}

/// How many messages are cached for one account + folder.
pub fn total(db: &Db, user_id: &str, account_id: &str, folder: &str) -> Result<i64, AppError> {
    count_filtered(db, user_id, account_id, folder, Filter::All)
}

/// Cached unread count of a folder.
pub fn unread(db: &Db, user_id: &str, account_id: &str, folder: &str) -> Result<i64, AppError> {
    count_filtered(db, user_id, account_id, folder, Filter::Unread)
}

/// The incremental sync checkpoint of a folder.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SyncState {
    pub uidvalidity: u32,
    pub uidnext: u32,
    pub highest_modseq: u64,
    pub server_total: u32,
    pub server_unread: u32,
}

pub fn sync_state(db: &Db, user_id: &str, account_id: &str, folder: &str) -> Result<Option<SyncState>, AppError> {
    let rows = db.query(
        "SELECT uidvalidity, uidnext, highest_modseq, server_total, server_unread FROM mail_sync_state \
         WHERE user_id = ?1 AND account_id = ?2 AND folder = ?3",
        &[Value::text(user_id), Value::text(account_id), Value::text(canon_folder(folder))],
    )?;
    Ok(rows.first().map(|r| SyncState {
        uidvalidity: as_i64(&r[0]) as u32,
        uidnext: as_i64(&r[1]) as u32,
        highest_modseq: as_i64(&r[2]) as u64,
        server_total: as_i64(&r[3]) as u32,
        server_unread: as_i64(&r[4]) as u32,
    }))
}

/// Record a completed sync: time, cached total and the server checkpoint.
pub fn save_sync_state(db: &Db, user_id: &str, account_id: &str, folder: &str, st: &SyncState) -> Result<(), AppError> {
    let folder = canon_folder(folder);
    let total = total(db, user_id, account_id, &folder)?;
    db.execute(
        "INSERT INTO mail_sync_state (account_id, folder, user_id, last_synced_at, total, uidvalidity, uidnext, \
         highest_modseq, server_total, server_unread) VALUES (?1, ?2, ?3, datetime('now'), ?4, ?5, ?6, ?7, ?8, ?9) \
         ON CONFLICT(account_id, folder) DO UPDATE SET last_synced_at = excluded.last_synced_at, total = excluded.total, \
         uidvalidity = excluded.uidvalidity, uidnext = excluded.uidnext, highest_modseq = excluded.highest_modseq, \
         server_total = excluded.server_total, server_unread = excluded.server_unread, user_id = excluded.user_id",
        &[
            Value::text(account_id),
            Value::text(&folder),
            Value::text(user_id),
            Value::Int(total),
            Value::Int(st.uidvalidity as i64),
            Value::Int(st.uidnext as i64),
            Value::Int(st.highest_modseq as i64),
            Value::Int(st.server_total as i64),
            Value::Int(st.server_unread as i64),
        ],
    )?;
    Ok(())
}

/// Record that a non-folder job ran (keeps `synced_recently` working for
/// marker rows such as the folder scan).
pub fn set_sync_state(db: &Db, user_id: &str, account_id: &str, folder: &str, total: i64) -> Result<(), AppError> {
    let folder = canon_folder(folder);
    db.execute(
        "INSERT INTO mail_sync_state (account_id, folder, user_id, last_synced_at, total) \
         VALUES (?1, ?2, ?3, datetime('now'), ?4) \
         ON CONFLICT(account_id, folder) DO UPDATE SET last_synced_at = excluded.last_synced_at, total = excluded.total",
        &[Value::text(account_id), Value::text(&folder), Value::text(user_id), Value::Int(total)],
    )?;
    Ok(())
}

// ── folder list ───────────────────────────────────────────────

/// One cached folder row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    pub name: String,
    pub special_use: String,
    pub total: i64,
    pub unread: i64,
}

impl Folder {
    pub fn to_json(&self) -> Json {
        json!({ "id": self.name, "name": self.name, "special_use": self.special_use, "total": self.total, "unread": self.unread })
    }
}

/// Replace the account's folder list with what the server just listed.
pub fn replace_folders(db: &Db, user_id: &str, account_id: &str, folders: &[crate::imap::FolderInfo]) -> Result<(), AppError> {
    batch(db, || {
        db.execute(
            "DELETE FROM mail_folders WHERE user_id = ?1 AND account_id = ?2",
            &[Value::text(user_id), Value::text(account_id)],
        )?;
        for f in folders {
            db.execute(
                "INSERT INTO mail_folders (account_id, name, user_id, special_use, total, unread, listed_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, datetime('now')) \
                 ON CONFLICT(account_id, name) DO UPDATE SET special_use = excluded.special_use, \
                 total = excluded.total, unread = excluded.unread, listed_at = excluded.listed_at",
                &[
                    Value::text(account_id),
                    Value::text(canon_folder(&f.name)),
                    Value::text(user_id),
                    Value::text(&f.special_use),
                    Value::Int(f.total as i64),
                    Value::Int(f.unread as i64),
                ],
            )?;
        }
        Ok(())
    })
}

pub fn folders(db: &Db, user_id: &str, account_id: &str) -> Result<Vec<Folder>, AppError> {
    let rows = db.query(
        "SELECT name, special_use, total, unread FROM mail_folders WHERE user_id = ?1 AND account_id = ?2 ORDER BY name",
        &[Value::text(user_id), Value::text(account_id)],
    )?;
    Ok(rows
        .iter()
        .map(|r| Folder { name: as_text(&r[0]), special_use: as_text(&r[1]), total: as_i64(&r[2]), unread: as_i64(&r[3]) })
        .collect())
}

/// Seconds since the folder list was last refreshed (None: never).
pub fn folders_age_secs(db: &Db, user_id: &str, account_id: &str) -> Result<Option<i64>, AppError> {
    let rows = db.query(
        "SELECT CAST((julianday('now') - julianday(MAX(listed_at))) * 86400 AS INTEGER) FROM mail_folders \
         WHERE user_id = ?1 AND account_id = ?2",
        &[Value::text(user_id), Value::text(account_id)],
    )?;
    Ok(rows.first().and_then(|r| match &r[0] {
        Value::Null => None,
        v => Some(as_i64(v)),
    }))
}

/// Update one folder's counts after a sync.
pub fn set_folder_counts(db: &Db, user_id: &str, account_id: &str, folder: &str, total: i64, unread: i64) -> Result<(), AppError> {
    db.execute(
        "UPDATE mail_folders SET total = ?4, unread = ?5 WHERE user_id = ?1 AND account_id = ?2 AND name = ?3",
        &[Value::text(user_id), Value::text(account_id), Value::text(canon_folder(folder)), Value::Int(total), Value::Int(unread)],
    )?;
    Ok(())
}

/// Nudge a folder's unread count (a message was marked read/unread here).
pub fn adjust_folder_unread(db: &Db, user_id: &str, account_id: &str, folder: &str, delta: i64) -> Result<(), AppError> {
    db.execute(
        "UPDATE mail_folders SET unread = MAX(0, unread + ?4) WHERE user_id = ?1 AND account_id = ?2 AND name = ?3",
        &[Value::text(user_id), Value::text(account_id), Value::text(canon_folder(folder)), Value::Int(delta)],
    )?;
    Ok(())
}

/// Names the well-known folders go by when the server has no SPECIAL-USE.
fn role_names(role: &str) -> &'static [&'static str] {
    match role {
        "\\Archive" => &["archive", "archives", "[gmail]/all mail", "all mail", "archivio", "archiv"],
        "\\Drafts" => &["drafts", "draft", "[gmail]/drafts", "inbox.drafts", "bozze", "entwürfe", "brouillons", "borradores"],
        "\\Trash" => &["trash", "deleted items", "deleted messages", "deleted", "bin", "[gmail]/trash", "inbox.trash", "cestino", "papierkorb", "corbeille", "papelera"],
        "\\Sent" => &["sent", "sent items", "sent mail", "sent messages", "[gmail]/sent mail", "inbox.sent", "posta inviata", "inviata", "gesendet", "envoyés"],
        "\\Junk" => &["junk", "spam", "junk e-mail", "[gmail]/spam", "posta indesiderata"],
        _ => &[],
    }
}

/// The account's folder for a role (`\Archive`, `\Drafts`, `\Trash`,
/// `\Sent`, `\Junk`): the SPECIAL-USE one, else a well-known name.
pub fn folder_for_role(folders: &[Folder], role: &str) -> Option<String> {
    if let Some(f) = folders.iter().find(|f| f.special_use.eq_ignore_ascii_case(role)) {
        return Some(f.name.clone());
    }
    // Gmail marks All Mail as \All, which is where archived mail lives.
    if role == "\\Archive" {
        if let Some(f) = folders.iter().find(|f| f.special_use.eq_ignore_ascii_case("\\All")) {
            return Some(f.name.clone());
        }
    }
    let names = role_names(role);
    for want in names {
        if let Some(f) = folders.iter().find(|f| f.name.to_lowercase() == *want) {
            return Some(f.name.clone());
        }
    }
    None
}

// ── signatures ────────────────────────────────────────────────

/// (text, html) signature of an account; empty strings when none.
pub fn signature(db: &Db, user_id: &str, account_id: &str) -> Result<(String, String), AppError> {
    let rows = db.query(
        "SELECT text, html FROM mail_signatures WHERE user_id = ?1 AND account_id = ?2",
        &[Value::text(user_id), Value::text(account_id)],
    )?;
    Ok(rows.first().map(|r| (as_text(&r[0]), as_text(&r[1]))).unwrap_or_default())
}

pub fn set_signature(db: &Db, user_id: &str, account_id: &str, text: &str, html: &str) -> Result<(), AppError> {
    db.execute(
        "INSERT INTO mail_signatures (account_id, user_id, text, html, updated_at) VALUES (?1, ?2, ?3, ?4, datetime('now')) \
         ON CONFLICT(account_id) DO UPDATE SET text = excluded.text, html = excluded.html, updated_at = excluded.updated_at \
         WHERE mail_signatures.user_id = excluded.user_id",
        &[Value::text(account_id), Value::text(user_id), Value::text(text), Value::text(html)],
    )?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    /// An in-memory database with every migration applied, statement by
    /// statement (the SDK's `execute` runs one statement per call).
    pub fn test_db() -> Db {
        let db = Db::open(":memory:").expect("memory db");
        for file in ["001_init.sql", "002_cache.sql", "003_threads_flags_drafts_fts.sql"] {
            let path = format!("{}/migrations/{file}", env!("CARGO_MANIFEST_DIR"));
            let sql = std::fs::read_to_string(&path).expect("migration");
            for stmt in split_sql(&sql) {
                db.execute(&stmt, &[]).unwrap_or_else(|e| panic!("{file}: {e}\n{stmt}"));
            }
        }
        db
    }

    /// Split a migration into statements; a trigger body (BEGIN ... END;)
    /// stays whole.
    fn split_sql(sql: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut cur = String::new();
        let mut in_trigger = false;
        for line in sql.lines() {
            let t = line.trim();
            if t.starts_with("--") || t.is_empty() {
                continue;
            }
            if t.to_ascii_uppercase().starts_with("CREATE TRIGGER") {
                in_trigger = true;
            }
            cur.push_str(line);
            cur.push('\n');
            let ends = if in_trigger { t.eq_ignore_ascii_case("END;") } else { t.ends_with(';') };
            if ends {
                out.push(std::mem::take(&mut cur));
                in_trigger = false;
            }
        }
        out
    }

    fn row(uid: &str, subject: &str, msgid: &str, irt: &str, refs: &[&str], date: &str, body: &str) -> Json {
        json!({
            "uid": uid, "subject": subject, "message_id": msgid, "in_reply_to": irt,
            "references": refs, "from_addr": "Ann <ann@example.com>", "to_addr": "me@example.com",
            "from_json": [{"name": "Ann", "email": "ann@example.com"}], "sent_at": date, "text": body,
            "seen": false, "flagged": false,
        })
    }

    #[test]
    fn inbox_spellings_share_one_cache_key() {
        for spelling in ["INBOX", "Inbox", "inbox", "iNbOx"] {
            assert_eq!(canon_folder(spelling), "INBOX", "{spelling} must fold");
        }
        // Every other folder keeps its exact (case-sensitive) name.
        assert_eq!(canon_folder("[Gmail]/Bozze"), "[Gmail]/Bozze");
        assert_eq!(canon_folder("Archive"), "Archive");
    }

    #[test]
    fn envelope_only_rows_are_not_a_body_hit() {
        assert!(has_body(&json!({ "text": "hello" })));
        assert!(has_body(&json!({ "html": "<p>hi</p>" })));
        assert!(has_body(&json!({ "text": "", "html": "<p>hi</p>" })));
        // The regression: an empty cached body must be treated as "not cached".
        assert!(!has_body(&json!({ "text": "", "html": "" })));
        assert!(!has_body(&json!({ "text": "   ", "html": "\n" })));
        assert!(!has_body(&json!({})));
    }

    #[test]
    fn fts_queries_are_prefix_terms_and_safe() {
        assert_eq!(fts_query("invoice march"), "\"invoice\"* \"march\"*");
        assert_eq!(fts_query("from:ann subject:plan"), "from_addr : \"ann\"* subject : \"plan\"*");
        assert_eq!(fts_query("a\"b OR -- *"), "\"ab\"* \"OR\"*");
        assert_eq!(fts_query("   "), "");
    }

    #[test]
    fn threads_group_replies_and_search_uses_the_index() {
        let db = test_db();
        let (u, a) = ("user", "acct");
        upsert(&db, u, a, "INBOX", &row("1", "Plan", "root@x", "", &[], "2026-01-01T10:00:00Z", "first draft of the plan")).unwrap();
        upsert(&db, u, a, "INBOX", &row("2", "Re: Plan", "r1@x", "root@x", &["root@x"], "2026-01-02T10:00:00Z", "looks good")).unwrap();
        // Only In-Reply-To: joins its parent's thread.
        upsert(&db, u, a, "INBOX", &row("3", "Re: Plan", "r2@x", "r1@x", &[], "2026-01-03T10:00:00Z", "agreed")).unwrap();
        upsert(&db, u, a, "INBOX", &row("4", "Other", "o@x", "", &[], "2026-01-04T10:00:00Z", "unrelated café")).unwrap();

        let threads = list_threads(&db, u, a, "INBOX", Filter::All, 60, 0).unwrap();
        assert_eq!(threads.len(), 2);
        assert_eq!(threads[0]["id"], "4");
        assert_eq!(threads[1]["id"], "3");
        assert_eq!(threads[1]["thread_count"], 3);
        assert_eq!(count_threads(&db, u, a, "INBOX", Filter::All).unwrap(), 2);
        let conv = thread_messages(&db, u, a, "root@x").unwrap();
        assert_eq!(conv.iter().map(|m| m["id"].as_str().unwrap()).collect::<Vec<_>>(), vec!["1", "2", "3"]);

        // FTS: diacritics folded, prefix match, column filter.
        assert_eq!(search(&db, u, Some(a), None, "cafe", 10).unwrap().len(), 1);
        assert_eq!(search(&db, u, Some(a), Some("INBOX"), "plan", 10).unwrap().len(), 3);
        assert_eq!(search(&db, u, Some(a), None, "from:ann agre", 10).unwrap()[0]["id"], "3");
        // An update re-indexes; a delete un-indexes.
        upsert(&db, u, a, "INBOX", &row("4", "Other", "o@x", "", &[], "2026-01-04T10:00:00Z", "changed text")).unwrap();
        assert!(search(&db, u, Some(a), None, "cafe", 10).unwrap().is_empty());
        delete_uids(&db, u, a, "INBOX", &["4".into()]).unwrap();
        assert!(search(&db, u, Some(a), None, "changed", 10).unwrap().is_empty());
    }

    #[test]
    fn flags_filters_and_starred_view() {
        let db = test_db();
        let (u, a) = ("user", "acct");
        upsert(&db, u, a, "INBOX", &row("1", "One", "1@x", "", &[], "2026-01-01T10:00:00Z", "a")).unwrap();
        upsert(&db, u, a, "Archive", &row("9", "Nine", "9@x", "", &[], "2026-01-02T10:00:00Z", "b")).unwrap();
        set_flag(&db, u, a, "Archive", &["9".into()], "flagged", true).unwrap();
        set_flag(&db, u, a, "INBOX", &["1".into()], "seen", true).unwrap();
        assert_eq!(list_filtered(&db, u, a, "INBOX", Filter::Unread, 60, 0).unwrap().len(), 0);
        let starred = list_filtered(&db, u, a, STARRED, Filter::All, 60, 0).unwrap();
        assert_eq!(starred.len(), 1);
        assert_eq!(starred[0]["folder"], "Archive");
        assert_eq!(count_filtered(&db, u, a, STARRED, Filter::All).unwrap(), 1);
        assert!(set_flag(&db, u, a, "INBOX", &["1".into()], "bogus", true).is_err());
    }

    #[test]
    fn role_folders_prefer_special_use() {
        let f = |name: &str, su: &str| Folder { name: name.into(), special_use: su.into(), total: 0, unread: 0 };
        let list = vec![f("INBOX", ""), f("Archivio", ""), f("Stuff", "\\Archive"), f("Cestino", "")];
        assert_eq!(folder_for_role(&list, "\\Archive").as_deref(), Some("Stuff"));
        assert_eq!(folder_for_role(&list, "\\Trash").as_deref(), Some("Cestino"));
        assert_eq!(folder_for_role(&list, "\\Drafts"), None);
        let gmail = vec![f("[Gmail]/All Mail", "\\All")];
        assert_eq!(folder_for_role(&gmail, "\\Archive").as_deref(), Some("[Gmail]/All Mail"));
    }
}
