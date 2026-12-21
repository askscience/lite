//! `lite-mail --mcp`: Mail's tools for AI clients, over MCP on stdin and
//! stdout (docs/mcp.md). Ported from LiteAura's mail agent tools
//! (`plugins/mail/src/tools`): the same names, parameters and results, on the
//! core's `api` and the window's database (`~/.local/share/lite/mail/mail.db`,
//! the passwords decrypted with the same key file).
//!
//! Lists, reads and searches come from the local cache (a folder older than a
//! minute is synced first). `mail_send` is the only way out: it is marked
//! destructive and open-world, so the chat asks the user to approve each
//! send (docs/chat.md); `mail_reply` only prepares a draft. `mail_delete`
//! moves to Trash and never deletes for good. After a change the window and
//! the widgets read the cache again.

use std::cell::OnceCell;
use std::rc::Rc;

use lite_compat::{AppError, Db};
use lite_mail_core::{api, attach, cache, compose, drafts, mail, sync, MIGRATIONS};
use lite_mcp::{ServerInfo, Tool, ToolError};
use serde_json::{json, Value};

use crate::{APP, USER};

const INSTRUCTIONS: &str = include_str!("../mcp/instructions.md");

/// The database and a runtime for the network calls, made on first use (so
/// `initialize` answers at once).
struct Ctx {
    db: OnceCell<Db>,
    rt: OnceCell<tokio::runtime::Runtime>,
}

impl Ctx {
    fn db(&self) -> Result<&Db, ToolError> {
        if let Some(db) = self.db.get() {
            return Ok(db);
        }
        let dir = lite_core::paths::data_dir("mail");
        lite_mail_core::crypto::set_key_file(dir.join("mail.key"));
        let path = dir.join("mail.db");
        let db = Db::open_file(&path).map_err(|e| ToolError::new(format!("{}: {e}", path.display())))?;
        if let Err(e) = db.migrate(MIGRATIONS) {
            eprintln!("{APP}: migrations: {e}");
        }
        Ok(self.db.get_or_init(|| db))
    }

    fn block_on<F: std::future::Future>(&self, f: F) -> Result<F::Output, ToolError> {
        if self.rt.get().is_none() {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| ToolError::new(e.to_string()))?;
            let _ = self.rt.set(rt);
        }
        Ok(self.rt.get().expect("runtime").block_on(f))
    }
}

/// Serves until stdin closes; the process exit code.
pub fn run() -> i32 {
    let info = ServerInfo::new(APP, env!("CARGO_PKG_VERSION")).title("Mail");
    match lite_mcp::serve_stdio(&info, INSTRUCTIONS.trim(), tools()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{APP}: mcp: {e}");
            1
        }
    }
}

/// After a change: the window and its widgets read their data again.
fn changed() {
    lite_core::bus::send(APP, "refresh");
    crate::notify_widgets();
}

fn err(e: AppError) -> ToolError {
    ToolError::new(e.to_string())
}

fn s(a: &Value, k: &str) -> Option<String> {
    match a.get(k) {
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    }
}

fn need(a: &Value, k: &str) -> Result<String, ToolError> {
    s(a, k).ok_or_else(|| ToolError::new(format!("missing `{k}`")))
}

/// The folder a tool names (`starred` is the starred view).
fn folder_param(a: &Value) -> String {
    api::wire_folder(a.get("folder").and_then(Value::as_str))
}

/// The real folder of message `id` (the starred view names none).
fn real_folder(db: &Db, account: &str, folder: &str, id: &str) -> Result<String, ToolError> {
    api::real_folder(db, USER, account, folder, id).map_err(err)
}

type Run = fn(&Ctx, &Value) -> Result<Value, ToolError>;

pub fn tools() -> Vec<Tool> {
    let ctx = Rc::new(Ctx { db: OnceCell::new(), rt: OnceCell::new() });
    let tool = |name: &str, run: Run| {
        let c = ctx.clone();
        Tool::new(name, move |a| run(&c, a))
    };
    let account = json!({ "type": "string", "description": "Account id or email; default the first verified." });
    let folder = json!({ "type": "string", "description": "Default INBOX; \"starred\" = starred mail of every folder." });
    let id = json!({ "type": "string", "description": "Message id from mail_list or mail_search." });
    let ids = json!({ "type": ["array", "string"], "items": { "type": "string" } });
    let list = json!({ "type": ["array", "string"], "items": { "type": "string" } });
    let msg_ref = json!({ "type": "object", "properties": { "folder": { "type": "string" }, "id": { "type": "string" } } });
    let targets = json!({ "type": "object", "properties": { "account": account, "folder": folder, "id": id, "ids": ids } });
    vec![
        tool("mail_archive", archive)
            .title("Archive")
            .description("Move messages to the account's Archive folder (created when missing).")
            .schema(targets.clone())
            .idempotent()
            .open_world(),
        tool("mail_delete", delete)
            .title("Move to Trash")
            .description("Move messages to Trash (recoverable). Mail already in Trash, or an account without Trash, is refused.")
            .schema(targets.clone())
            .destructive()
            .open_world(),
        tool("mail_drafts", drafts_tool)
            .title("Drafts")
            .description("List, get, save (no id: new) or delete unsent drafts. Send one with mail_send { draft_id }.")
            .schema(json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "get", "save", "delete"], "default": "list" },
                    "account": account, "id": { "type": "string" }, "to": list, "cc": list, "bcc": list,
                    "subject": { "type": "string" }, "body": { "type": "string" }
                }
            }))
            .destructive()
            .open_world(),
        tool("mail_list", list_tool)
            .title("List mail")
            .description("Up to 60 envelopes of a folder from the local cache, newest first.")
            .schema(json!({
                "type": "object",
                "properties": {
                    "account": account, "folder": folder,
                    "page": { "type": "integer", "minimum": 0 },
                    "filter": { "type": "string", "enum": ["unread", "flagged"] },
                    "threads": { "type": "boolean", "description": "One row per conversation." }
                }
            }))
            .read_only()
            .open_world(),
        tool("mail_mark", mark)
            .title("Mark")
            .description("Mark messages read/unread and/or starred/unstarred. Pass seen and/or flagged.")
            .schema(json!({
                "type": "object",
                "properties": { "account": account, "folder": folder, "id": id, "ids": ids, "seen": { "type": "boolean" }, "flagged": { "type": "boolean" } }
            }))
            .idempotent()
            .open_world(),
        tool("mail_move", move_tool)
            .title("Move")
            .description("Move messages to another existing folder of the same account.")
            .schema(json!({
                "type": "object",
                "properties": { "account": account, "folder": folder, "id": id, "ids": ids, "to": { "type": "string" } },
                "required": ["to"]
            }))
            .idempotent()
            .open_world(),
        tool("mail_read", read)
            .title("Read")
            .description("One full message: subject, from, to, cc, date, body, flags, thread_id, attachments.")
            .schema(json!({ "type": "object", "properties": { "account": account, "folder": folder, "id": id }, "required": ["id"] }))
            .read_only()
            .open_world(),
        tool("mail_reply", reply)
            .title("Prepare reply")
            .description("Prepare a reply, reply-all or forward as a DRAFT (nothing is sent): recipients, subject, quote and signature filled in; body is your text above the quote. Then mail_send with draft_id.")
            .schema(json!({
                "type": "object",
                "properties": {
                    "account": account, "folder": folder, "id": id,
                    "mode": { "type": "string", "enum": ["reply", "reply_all", "forward"], "default": "reply" },
                    "body": { "type": "string" },
                    "to": { "type": ["array", "string"], "items": { "type": "string" }, "description": "Required for a forward." }
                },
                "required": ["id"]
            }))
            .open_world(),
        tool("mail_save_attachment", save_attachment)
            .title("Save attachment")
            .description("Save an attachment into the home; returns its home-relative path.")
            .schema(json!({
                "type": "object",
                "properties": {
                    "account": account, "folder": folder, "id": id,
                    "index": { "type": "integer", "minimum": 0, "description": "Position in mail_read's attachments, default 0." },
                    "dir": { "type": "string", "description": "Home-relative folder, default Downloads." }
                },
                "required": ["id"]
            }))
            .destructive()
            .open_world(),
        tool("mail_search", search)
            .title("Search mail")
            .description("Full-text search of cached mail (word prefixes; from:, to:, subject: narrow a word). No folder: all folders.")
            .schema(json!({ "type": "object", "properties": { "account": account, "folder": { "type": "string" }, "query": { "type": "string" } }, "required": ["query"] }))
            .read_only()
            .open_world(),
        tool("mail_send", send)
            .title("Send email")
            .description("Send an email (the user approves). attachments: home-relative paths, 18 MB total. reply_to/forward_of {folder, id} keep the thread; draft_id sends and deletes that draft.")
            .schema(json!({
                "type": "object",
                "properties": {
                    "account": account, "to": list, "cc": list, "bcc": list,
                    "subject": { "type": "string" }, "body": { "type": "string" },
                    "attachments": { "type": ["array", "string"], "items": { "type": "string" } },
                    "reply_to": msg_ref, "forward_of": msg_ref, "draft_id": { "type": "string" }
                }
            }))
            .destructive()
            .open_world(),
        tool("mail_status", status)
            .title("Mail accounts")
            .description("Which mail accounts are configured, verified and connected.")
            .read_only(),
        tool("mail_sync", sync_tool)
            .title("Sync mail")
            .description("Bring a folder of the cache up to date now (default INBOX).")
            .aliases(&["refresh_mail", "sync_mail"])
            .schema(json!({ "type": "object", "properties": { "account": account, "folder": { "type": "string" } } }))
            .idempotent()
            .open_world(),
        tool("mail_thread", thread)
            .title("Conversation")
            .description("Every cached message of a conversation, oldest first; bodies shortened.")
            .schema(json!({ "type": "object", "properties": { "account": account, "folder": folder, "id": id }, "required": ["id"] }))
            .read_only()
            .open_world(),
    ]
}

fn status(c: &Ctx, _: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let accounts = mail::list_accounts(db, USER).map_err(err)?;
    Ok(json!({
        "configured": accounts.iter().any(|a| a.verified),
        "accounts": accounts.iter().map(|a| a.to_json(false)).collect::<Vec<_>>(),
    }))
}

fn list_tool(c: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let acct = mail::resolve_account(db, USER, s(a, "account").as_deref()).map_err(err)?;
    let folder = folder_param(a);
    let page = a.get("page").and_then(Value::as_u64).unwrap_or(0) as usize;
    let filter = cache::Filter::parse(a.get("filter").and_then(Value::as_str));
    let threads = a.get("threads").and_then(Value::as_bool).unwrap_or(false);
    if folder != cache::STARRED {
        c.block_on(sync::ensure_fresh(db, USER, &acct, &folder, true))?.map_err(err)?;
    }
    let off = page * cache::PAGE_SIZE;
    let (messages, total) = if threads {
        (cache::list_threads(db, USER, &acct.id, &folder, filter, cache::PAGE_SIZE, off), cache::count_threads(db, USER, &acct.id, &folder, filter))
    } else {
        (cache::list_filtered(db, USER, &acct.id, &folder, filter, cache::PAGE_SIZE, off), cache::count_filtered(db, USER, &acct.id, &folder, filter))
    };
    Ok(json!({ "folder": api::shown_folder(&folder), "messages": messages.map_err(err)?, "total": total.map_err(err)?, "page": page, "threads": threads }))
}

fn read(c: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let acct = mail::resolve_account(db, USER, s(a, "account").as_deref()).map_err(err)?;
    let id = need(a, "id")?;
    let folder = real_folder(db, &acct.id, &folder_param(a), &id)?;
    let mut m = c.block_on(compose::load_message(db, USER, &acct, &folder, &id))?.map_err(err)?;
    if let Some(o) = m.as_object_mut() {
        o.insert("folder".into(), json!(folder));
        o.insert("account".into(), json!(acct.email));
        // The model reads the text; the HTML would only cost tokens.
        if o.get("text").and_then(Value::as_str).is_some_and(|t| !t.trim().is_empty()) {
            o.remove("html");
        }
        if let Some(t) = o.get("text").and_then(Value::as_str) {
            let t = api::clip(t, 16_000);
            o.insert("text".into(), json!(t));
        }
    }
    Ok(m)
}

fn search(c: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let query = need(a, "query")?;
    let r = c.block_on(api::search(db, USER, s(a, "account").as_deref(), s(a, "folder").as_deref(), &query))?.map_err(err)?;
    Ok(json!({ "query": query, "messages": r["messages"] }))
}

fn sync_tool(c: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let acct = mail::resolve_account(db, USER, s(a, "account").as_deref()).map_err(err)?;
    let folder = s(a, "folder").unwrap_or_else(|| "INBOX".into());
    let r = c.block_on(sync::sync_folder(db, USER, acct, folder))?.map_err(err)?;
    changed();
    Ok(r)
}

fn send(c: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let acct = mail::resolve_account(db, USER, s(a, "account").as_deref()).map_err(err)?;
    let draft_id = s(a, "draft_id");
    let draft = match &draft_id {
        Some(id) => Some(drafts::get(db, USER, id).map_err(err)?.ok_or_else(|| ToolError::new("draft not found"))?),
        None => None,
    };
    let from_draft = |k: &str| draft.as_ref().map(|d| api::str_array(&d[k])).unwrap_or_default();
    let given = |k: &str| api::str_array(a.get(k).unwrap_or(&Value::Null));
    let mut to = given("to");
    if to.is_empty() {
        to = from_draft("to");
    }
    if to.is_empty() {
        return Err(ToolError::new("mail_send requires at least one recipient in 'to'"));
    }
    let cc = if a.get("cc").is_some() { given("cc") } else { from_draft("cc") };
    let bcc = if a.get("bcc").is_some() { given("bcc") } else { from_draft("bcc") };
    let text_of = |k: &str| s(a, k).or_else(|| draft.as_ref().and_then(|d| d[k].as_str().map(String::from))).unwrap_or_default();
    let subject = text_of("subject");
    let body = text_of("body");
    api::check_has_content(&subject, &body).map_err(err)?;
    let folder = folder_param(a);
    let mut reply_to = api::message_ref(a.get("reply_to"), &folder);
    if reply_to.is_none() {
        if let Some(d) = &draft {
            let (f, u) = (d["reply_folder"].as_str().unwrap_or(""), d["reply_uid"].as_str().unwrap_or(""));
            if !f.is_empty() && !u.is_empty() {
                reply_to = Some((f.to_string(), u.to_string()));
            }
        }
    }
    let forward_of = api::message_ref(a.get("forward_of"), &folder);
    let refs: Vec<attach::AttachmentRef> = match a.get("attachments") {
        Some(Value::String(p)) => vec![attach::AttachmentRef { path: p.clone(), filename: None }],
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|it| match it {
                Value::String(p) => Some(attach::AttachmentRef { path: p.clone(), filename: None }),
                Value::Object(_) => serde_json::from_value(it.clone()).ok(),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    let home = crate::home().to_string_lossy().into_owned();
    let files = attach::load_refs(USER, Some(&home), &refs, 0).map_err(err)?;
    // A draft's rich version goes out unless the assistant wrote a new body.
    let html = draft.as_ref().and_then(|d| d["html"].as_str()).filter(|h| !h.trim().is_empty() && a.get("body").is_none()).map(String::from);
    let in_reply_to = draft.as_ref().and_then(|d| d["in_reply_to"].as_str()).filter(|s| !s.is_empty()).map(String::from);
    let references = draft.as_ref().map(|d| api::str_array(&d["references"])).unwrap_or_default();
    let input = api::SendInput { account: Some(acct.id.clone()), to, cc, bcc, subject, text: body, html, reply_to: reply_to.clone(), forward_of, in_reply_to, references, draft_id };
    let mut r = c.block_on(api::send(db, USER, input, files))?.map_err(err)?;
    r["reply"] = json!(reply_to.is_some());
    changed();
    Ok(r)
}

fn save_attachment(c: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let id = need(a, "id")?;
    let index = a.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
    let home = crate::home().to_string_lossy().into_owned();
    let folder = folder_param(a);
    let r = c.block_on(api::attachment_save(db, USER, &home, s(a, "account").as_deref(), Some(&folder), &id, index, s(a, "dir").as_deref()))?.map_err(err)?;
    Ok(json!({ "path": r["path"], "name": r["name"], "size": r["size"] }))
}

/// Account, real folder and ids of an action tool's call.
fn target(db: &Db, a: &Value) -> Result<(mail::Account, String, Vec<String>), ToolError> {
    let acct = mail::resolve_account(db, USER, s(a, "account").as_deref()).map_err(err)?;
    let ids = api::ids_param(a);
    if ids.is_empty() {
        return Err(ToolError::new("pass the message `id` (or `ids`) from mail_list/mail_search"));
    }
    if ids.len() > 200 {
        return Err(ToolError::new("at most 200 messages per call"));
    }
    let folder = real_folder(db, &acct.id, &folder_param(a), &ids[0])?;
    Ok((acct, folder, ids))
}

fn mark(c: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let seen = a.get("seen").and_then(Value::as_bool);
    let flagged = a.get("flagged").and_then(Value::as_bool);
    if seen.is_none() && flagged.is_none() {
        return Err(ToolError::new("mail_mark needs `seen` and/or `flagged`"));
    }
    let (acct, folder, ids) = target(db, a)?;
    if let Some(on) = seen {
        c.block_on(sync::set_flag(db, USER, &acct, &folder, ids.clone(), "seen", on))?.map_err(err)?;
    }
    if let Some(on) = flagged {
        c.block_on(sync::set_flag(db, USER, &acct, &folder, ids.clone(), "flagged", on))?.map_err(err)?;
    }
    changed();
    Ok(json!({ "count": ids.len(), "folder": folder, "seen": seen, "flagged": flagged }))
}

fn move_tool(c: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let to = need(a, "to")?;
    let (acct, folder, ids) = target(db, a)?;
    let r = c.block_on(sync::move_messages(db, USER, &acct, &folder, ids, &to))?.map_err(err)?;
    changed();
    Ok(r)
}

fn archive(c: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let (acct, folder, ids) = target(db, a)?;
    let r = c.block_on(sync::archive(db, USER, &acct, &folder, ids))?.map_err(err)?;
    changed();
    Ok(r)
}

fn delete(c: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let (acct, folder, ids) = target(db, a)?;
    let r = c.block_on(api::trash_only(db, USER, Some(&acct.id), Some(&folder), ids))?.map_err(err)?;
    changed();
    Ok(r)
}

fn reply(c: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let acct = mail::resolve_account(db, USER, s(a, "account").as_deref()).map_err(err)?;
    let id = need(a, "id")?;
    let folder = real_folder(db, &acct.id, &folder_param(a), &id)?;
    let mode = compose::Mode::parse(a.get("mode").and_then(Value::as_str), false);
    let prepared = c.block_on(compose::prepare(db, USER, &acct, &folder, &id, mode))?.map_err(err)?;
    let mut to = api::str_array(&prepared["to"]);
    let extra = api::str_array(a.get("to").unwrap_or(&Value::Null));
    if !extra.is_empty() {
        to = extra;
    }
    let cc = api::str_array(&prepared["cc"]);
    if to.is_empty() && mode == compose::Mode::Forward {
        return Err(ToolError::new("a forward needs `to`"));
    }
    let (sig, _) = cache::signature(db, USER, &acct.id).map_err(err)?;
    let text = s(a, "body").unwrap_or_default();
    let body = api::reply_body(&text, &sig, prepared["quote"].as_str().unwrap_or(""));
    let subject = prepared["subject"].as_str().unwrap_or("").to_string();
    let forward = mode == compose::Mode::Forward;
    let input = drafts::DraftInput {
        id: None,
        account_id: Some(acct.id.clone()),
        to: to.clone(),
        cc: cc.clone(),
        bcc: Vec::new(),
        subject: subject.clone(),
        body: body.clone(),
        html: None,
        in_reply_to: prepared["in_reply_to"].as_str().filter(|s| !s.is_empty()).map(String::from),
        references: api::str_array(&prepared["references"]),
        reply_folder: (!forward).then(|| folder.clone()),
        reply_uid: (!forward).then(|| id.clone()),
        flush: true,
    };
    let draft = c.block_on(drafts::save(db, USER, &acct, input))?.map_err(err)?;
    changed();
    Ok(json!({
        "draft_id": draft["id"],
        "mode": prepared["mode"],
        "to": to,
        "cc": cc,
        "subject": subject,
        "body": api::clip(&body, 4000),
        "reply_to": { "folder": folder, "id": id },
        "next": "Show the user the draft; once they agree call mail_send with draft_id plus the same to, cc and subject (no body).",
    }))
}

fn drafts_tool(c: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let action = s(a, "action").unwrap_or_else(|| "list".into());
    let id = s(a, "id");
    let need_id = || id.clone().ok_or_else(|| ToolError::new(format!("mail_drafts {action} needs `id`")));
    let get = |id: &str| drafts::get(db, USER, id).map_err(err)?.ok_or_else(|| ToolError::new("draft not found"));
    match action.as_str() {
        "list" => {
            let acct = match s(a, "account") {
                Some(name) => Some(mail::resolve_account(db, USER, Some(&name)).map_err(err)?.id),
                None => None,
            };
            let list: Vec<Value> = drafts::list(db, USER, acct.as_deref())
                .map_err(err)?
                .into_iter()
                .map(|d| json!({ "id": d["id"], "to": d["to"], "subject": d["subject"], "updated_at": d["updated_at"], "snippet": api::clip(d["body"].as_str().unwrap_or(""), 160) }))
                .collect();
            Ok(json!({ "action": "list", "drafts": list }))
        }
        "get" => {
            let mut d = get(&need_id()?)?;
            d["body"] = json!(api::clip(d["body"].as_str().unwrap_or(""), 8000));
            if let Some(o) = d.as_object_mut() {
                o.remove("html");
            }
            Ok(json!({ "action": "get", "draft": d }))
        }
        "save" => {
            let existing = match &id {
                Some(i) => Some(get(i)?),
                None => None,
            };
            let account_id = existing.as_ref().and_then(|d| d["account_id"].as_str().map(String::from)).or_else(|| s(a, "account"));
            let acct = mail::resolve_account(db, USER, account_id.as_deref()).map_err(err)?;
            let keep = |k: &str| match a.get(k) {
                Some(v) => api::str_array(v),
                None => existing.as_ref().map(|d| api::str_array(&d[k])).unwrap_or_default(),
            };
            let text = |k: &str| s(a, k).or_else(|| existing.as_ref().and_then(|d| d[k].as_str().map(String::from))).unwrap_or_default();
            let opt = |k: &str| existing.as_ref().and_then(|d| d[k].as_str()).filter(|s| !s.is_empty()).map(String::from);
            let input = drafts::DraftInput {
                id: id.clone(),
                account_id: Some(acct.id.clone()),
                to: keep("to"),
                cc: keep("cc"),
                bcc: keep("bcc"),
                subject: text("subject"),
                body: text("body"),
                // A body written by the assistant replaces the rich version.
                html: if a.get("body").is_some() { None } else { opt("html") },
                in_reply_to: opt("in_reply_to"),
                references: existing.as_ref().map(|d| api::str_array(&d["references"])).unwrap_or_default(),
                reply_folder: opt("reply_folder"),
                reply_uid: opt("reply_uid"),
                flush: true,
            };
            let d = c.block_on(drafts::save(db, USER, &acct, input))?.map_err(err)?;
            changed();
            Ok(json!({ "action": "save", "id": d["id"], "subject": d["subject"], "to": d["to"] }))
        }
        "delete" => {
            let id = need_id()?;
            let d = get(&id)?;
            let acct = mail::resolve_account(db, USER, d["account_id"].as_str()).map_err(err)?;
            let deleted = c.block_on(drafts::remove(db, USER, &acct, &id))?.map_err(err)?;
            changed();
            Ok(json!({ "action": "delete", "id": id, "deleted": deleted }))
        }
        other => Err(ToolError::new(format!("unknown action {other}; use list, get, save or delete"))),
    }
}

fn thread(c: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let db = c.db()?;
    let id = need(a, "id")?;
    let folder = folder_param(a);
    let r = c.block_on(api::thread(db, USER, s(a, "account").as_deref(), Some(&folder), &id))?.map_err(err)?;
    let messages = r["messages"].as_array().cloned().unwrap_or_default();
    let per = (24_000 / messages.len().max(1)).clamp(600, 6000);
    let out: Vec<Value> = messages
        .iter()
        .map(|m| {
            json!({
                "id": m["id"], "folder": m["folder"], "from": m["from"], "to": m["to"], "cc": m["cc"],
                "date": m["date"], "subject": m["subject"], "seen": m["seen"], "flagged": m["flagged"],
                "body": api::clip(m["text"].as_str().unwrap_or(""), per),
            })
        })
        .collect();
    Ok(json!({ "thread_id": r["thread_id"], "folder": r["folder"], "messages": out }))
}
