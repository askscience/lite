//! `lite-contacts --mcp`: the address book's tools for AI clients, over MCP on
//! stdin and stdout (docs/mcp.md). Ported from LiteAura's contacts agent tools
//! (`plugins/contacts/src/tools`): same names, parameters and results, on the
//! window's database (`~/.local/share/lite/contacts/contacts.db`, its account
//! key next to it). After a change the window and the widgets read it again.

use std::cell::OnceCell;
use std::rc::Rc;

use lite_compat::Db;
use lite_contacts_core::model::Contact;
use lite_contacts_core::{birthdays, carddav, crypto, dupes, home, ops, store, vcard, MIGRATIONS};
use lite_mcp::{Args, ServerInfo, Tool, ToolError};
use lite_ui::pinned;
use serde_json::{json, Value};

use crate::{model, APP, USER};

const INSTRUCTIONS: &str = include_str!("../mcp/instructions.md");

/// The database, opened on the first call (so `initialize` answers at once).
struct Ctx {
    db: OnceCell<Db>,
}

impl Ctx {
    fn db(&self) -> Result<&Db, ToolError> {
        if let Some(db) = self.db.get() {
            return Ok(db);
        }
        let dir = lite_core::paths::data_dir("contacts");
        crypto::set_key_file(dir.join("contacts.key"));
        let path = dir.join("contacts.db");
        let db = Db::open_file(&path).map_err(|e| ToolError::new(format!("{}: {e}", path.display())))?;
        if let Err(e) = db.migrate(MIGRATIONS) {
            eprintln!("{APP}: migrations: {e}");
        }
        Ok(self.db.get_or_init(|| db))
    }
}

/// Serves until stdin closes; the process exit code.
pub fn run() -> i32 {
    let info = ServerInfo::new(APP, env!("CARGO_PKG_VERSION")).title("Contacts");
    match lite_mcp::serve_stdio(&info, INSTRUCTIONS.trim(), tools()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{APP}: mcp: {e}");
            1
        }
    }
}

/// The address book changed: the window (when it runs) and the widgets read it again.
fn changed() {
    lite_core::bus::send(APP, "refresh");
    crate::notify_widgets();
}

/// The user's home: import and export stay inside it.
fn user_home() -> std::path::PathBuf {
    home::home_for(USER, std::env::var("HOME").ok().as_deref())
}

fn pins(c: &Ctx, p: &Value) -> Result<Value, ToolError> {
    lite_ui::i18n::load(APP, include_str!("../i18n/en.json"));
    let rows = model::rows(store::list(c.db()?, USER)?, "family");
    pinned::tool(APP, p, &model::tag_groups(&rows), false).map_err(ToolError::new)
}

type Run = fn(&Ctx, &Value) -> Result<Value, ToolError>;

pub fn tools() -> Vec<Tool> {
    let ctx = Rc::new(Ctx { db: OnceCell::new() });
    let tool = |name: &str, run: Run| {
        let c = ctx.clone();
        Tool::new(name, move |a| run(&c, a))
    };
    let id = json!({ "type": "string", "description": "An id from contacts_search, or a name matching one contact." });
    let ids = json!({ "type": "array", "items": { "type": "string" } });
    vec![
        tool("contacts_search", search)
            .title("Search contacts")
            .description("Find contacts by any word of name, nickname, email, phone, company, city or group (accent- and case-insensitive).")
            .aliases(&["find_contact", "search_contacts", "lookup_contact"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "group": { "type": "string" },
                    "favorites": { "type": "boolean", "description": "Only starred contacts." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 10 }
                }
            }))
            .read_only(),
        tool("contacts_get", get)
            .title("Read contact")
            .description("Every detail of one contact; also shows it in the Contacts window when that is open.")
            .aliases(&["get_contact", "show_contact", "open_contact"])
            .schema(json!({ "type": "object", "properties": { "contact_id": id }, "required": ["contact_id"] }))
            .read_only(),
        tool("contacts_create", create)
            .title("Add contact")
            .description("Add a contact; it needs at least a name, company, email or phone. Returns it with its contact_id.")
            .aliases(&["add_contact", "create_contact", "new_contact", "save_contact"])
            .schema(json!({ "type": "object", "properties": contact_fields(false) })),
        tool("contacts_update", update)
            .title("Update contact")
            .description("Change a contact: any contacts_create field, and only the fields given. A list given replaces the stored one; add_* append.")
            .aliases(&["update_contact", "edit_contact"])
            .schema(json!({ "type": "object", "properties": contact_fields(true), "required": ["contact_id"], "additionalProperties": true })),
        tool("contacts_delete", delete)
            .title("Delete contacts")
            .description("Permanently delete contacts, also from their CardDAV server. Only when the user asks.")
            .aliases(&["delete_contact", "remove_contact"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "contact_id": id,
                    "contact_ids": ids,
                    "confirm": { "type": "boolean", "description": "Must be true." }
                },
                "required": ["confirm"]
            }))
            .destructive(),
        tool("contacts_import", import)
            .title("Import vCards")
            .description("Import vCards (2.1, 3.0, 4.0) from a .vcf in the user's home or from text. A known UID updates that contact.")
            .aliases(&["import_contacts", "import_vcard"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Home-relative .vcf file." },
                    "vcf": { "type": "string", "description": "vCard text, instead of path." },
                    "account": { "type": "string", "description": "CardDAV account id or label to add them to." }
                }
            })),
        tool("contacts_export", export)
            .title("Export vCards")
            .description("Save contacts as a .vcf in the user's home: the ids given, else those matching query, else a group, else everyone. Never overwrites.")
            .aliases(&["export_contacts", "export_vcard"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "contact_ids": ids,
                    "query": { "type": "string" },
                    "group": { "type": "string" },
                    "version": { "type": "string", "enum": ["3.0", "4.0"], "default": "3.0" },
                    "path": { "type": "string", "description": "Home-relative file or folder; default Documents/<name>.vcf." }
                }
            })),
        tool("contacts_birthdays", birthdays)
            .title("Birthdays")
            .description("Birthdays in a date range, in date order, with the age reached when the year is known.")
            .aliases(&["birthdays", "upcoming_birthdays"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "from": { "type": "string", "description": "YYYY-MM-DD or \"today\" (default)." },
                    "to": { "type": "string", "description": "YYYY-MM-DD; wins over days." },
                    "days": { "type": "integer", "minimum": 0, "maximum": 731, "default": 30 }
                }
            }))
            .read_only(),
        tool("contacts_pins", pins).title("Pinned tags").description(pinned::TOOL_ABOUT).schema(pinned::tool_schema()),
        tool("contacts_groups", groups)
            .title("Contact groups")
            .description("List groups with member counts, or add/remove contacts, rename a group (to) or delete it (contacts stay).")
            .aliases(&["contact_groups", "contacts_labels"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "add", "remove", "rename", "delete"], "default": "list" },
                    "group": { "type": "string" },
                    "to": { "type": "string", "description": "New name for rename." },
                    "contact_ids": ids
                }
            }))
            .destructive(),
        tool("contacts_duplicates", duplicates)
            .title("Find duplicates")
            .description("Groups of contacts that look like the same person (same email, phone or full name), each with a reason.")
            .aliases(&["find_duplicate_contacts"])
            .read_only(),
        tool("contacts_merge", merge)
            .title("Merge contacts")
            .description("Merge contacts into the first id, which gets the others' missing details; the others are deleted.")
            .aliases(&["merge_contacts"])
            .schema(json!({
                "type": "object",
                "properties": { "contact_ids": { "type": "array", "items": { "type": "string" }, "minItems": 2 } },
                "required": ["contact_ids"]
            }))
            .destructive(),
        tool("contacts_sync", sync)
            .title("Sync contacts")
            .description("Two-way sync with the CardDAV accounts (added only in the Contacts window) and list them.")
            .aliases(&["sync_contacts", "carddav_sync"])
            .schema(json!({ "type": "object", "properties": { "account": { "type": "string", "description": "Account id or label; default all." } } }))
            .open_world(),
        tool("contacts_settings", settings)
            .title("Contacts settings")
            .description("Read or change the preferences: a notification on birthdays, and list order by family or given name.")
            .schema(json!({
                "type": "object",
                "properties": {
                    "birthday_reminders": { "type": "boolean" },
                    "sort_order": { "type": "string", "enum": ["family", "given"] }
                }
            }))
            .idempotent(),
    ]
}

/// The contact fields `contacts_create` takes; `contacts_update` takes the same
/// ones (they are not listed twice, to keep the tool list short) and these.
fn contact_fields(update: bool) -> Value {
    let list = json!({ "type": "array", "items": { "type": ["string", "object"] } });
    if update {
        return json!({
            "contact_id": { "type": "string", "description": "An id from contacts_search, or a name matching one contact." },
            "add_emails": list,
            "add_phones": list,
            "add_groups": { "type": "array", "items": { "type": "string" } },
            "remove_photo": { "type": "boolean" },
            "account": { "type": "string", "description": "Move to this CardDAV account (\"\" = this device only)." }
        });
    }
    json!({
        "given_name": { "type": "string" },
        "family_name": { "type": "string" },
        "middle_name": { "type": "string" },
        "prefix": { "type": "string" },
        "suffix": { "type": "string" },
        "nickname": { "type": "string" },
        "name": { "type": "string", "description": "A full name, split into given and family name." },
        "company": { "type": "string" },
        "department": { "type": "string" },
        "title": { "type": "string" },
        "birthday": { "type": "string", "description": "YYYY-MM-DD, or --MM-DD without the year." },
        "notes": { "type": "string" },
        "favorite": { "type": "boolean" },
        "emails": { "type": "array", "items": { "type": ["string", "object"] }, "description": "Strings or {label, value}; label home, work, mobile, other or any text." },
        "phones": list,
        "urls": list,
        "addresses": { "type": "array", "items": { "type": "object" }, "description": "{label, street, city, region, postal_code, country}." },
        "groups": { "type": "array", "items": { "type": "string" } },
        "account": { "type": "string", "description": "CardDAV account id or label to keep it in." },
        "photo_path": { "type": "string", "description": "An image in the user's home." }
    })
}

/// The contact a tool names: `contact_id` (an id or a name).
fn contact_ref(a: &Value) -> Result<String, ToolError> {
    a.param_str("contact_id").filter(|s| !s.trim().is_empty()).ok_or_else(|| ToolError::new("contact_id required"))
}

fn id_list(a: &Value, key: &str) -> Vec<String> {
    a.param_str_list(key).unwrap_or_default()
}

/// The row the model sees for a contact in a list.
fn brief(c: &Contact) -> Value {
    let mut v = json!({ "contact_id": c.id, "name": c.display_name() });
    let o = v.as_object_mut().expect("object");
    if !c.emails.is_empty() {
        o.insert("emails".into(), json!(c.emails));
    }
    if !c.phones.is_empty() {
        o.insert("phones".into(), json!(c.phones));
    }
    if !c.company.is_empty() {
        o.insert("company".into(), json!(c.company));
    }
    if !c.nickname.is_empty() {
        o.insert("nickname".into(), json!(c.nickname));
    }
    if !c.groups.is_empty() {
        o.insert("groups".into(), json!(c.groups));
    }
    if !c.birthday.is_empty() {
        o.insert("birthday".into(), json!(c.birthday));
    }
    if c.favorite {
        o.insert("favorite".into(), json!(true));
    }
    v
}

fn search(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let db = ctx.db()?;
    let query = a.param_str("query").unwrap_or_default();
    let limit = a.param_u32("limit").unwrap_or(10).clamp(1, 100) as usize;
    let mut found = store::search(db, USER, &query, 2000)?;
    if let Some(g) = a.param_str("group").filter(|g| !g.trim().is_empty()) {
        let gf = lite_contacts_core::text::fold(g.trim());
        found.retain(|c| c.groups.iter().any(|x| lite_contacts_core::text::fold(x) == gf));
    }
    if a.param_bool("favorites").unwrap_or(false) {
        found.retain(|c| c.favorite);
    }
    let total = found.len();
    let rows: Vec<Value> = found.iter().take(limit).map(brief).collect();
    Ok(json!({ "query": query, "contacts": rows, "count": rows.len(), "total": total }))
}

fn get(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let c = store::resolve(ctx.db()?, USER, &contact_ref(a)?)?;
    // LiteAura opened it in the window; here only a window already open shows it.
    lite_core::bus::send(APP, &format!("open {}", c.id));
    Ok(c.to_tool_json())
}

fn photo(c: Contact, db: &Db, a: &Value, can_remove: bool) -> Result<Contact, ToolError> {
    if let Some(p) = a.param_str("photo_path").filter(|p| !p.trim().is_empty()) {
        let bytes = home::read(&user_home(), &p, lite_contacts_core::photo::MAX_INPUT as u64)?;
        return Ok(ops::set_photo(db, USER, &c.id, Some(bytes))?);
    }
    if can_remove && a.param_bool("remove_photo").unwrap_or(false) {
        return Ok(ops::set_photo(db, USER, &c.id, None)?);
    }
    Ok(c)
}

fn create(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let db = ctx.db()?;
    let mut params = a.clone();
    if let Some(acc) = a.param_str("account") {
        params["account_id"] = json!(acc);
    }
    let c = ops::create(db, USER, &params)?;
    let c = photo(c, db, a, false)?;
    changed();
    Ok(c.to_tool_json())
}

fn update(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let db = ctx.db()?;
    let target = store::resolve(db, USER, &contact_ref(a)?)?;
    let mut params = a.clone();
    if let Some(obj) = params.as_object_mut() {
        if let Some(acc) = obj.remove("account") {
            obj.insert("account_id".into(), acc);
        }
    }
    let c = ops::update(db, USER, &target.id, &params)?;
    let c = photo(c, db, a, true)?;
    changed();
    Ok(c.to_tool_json())
}

fn delete(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    if !a.param_bool("confirm").unwrap_or(false) {
        return Err(ToolError::new("deleting needs confirm: true (ask the user first)"));
    }
    let db = ctx.db()?;
    let mut ids = id_list(a, "contact_ids");
    if ids.is_empty() {
        ids.push(store::resolve(db, USER, &contact_ref(a)?)?.id);
    }
    let mut names = Vec::new();
    for id in &ids {
        let c = store::resolve(db, USER, id)?;
        if store::delete(db, USER, &c.id)? {
            names.push(c.display_name());
        }
    }
    if !names.is_empty() {
        changed();
    }
    Ok(json!({ "deleted": names.len(), "names": names }))
}

fn import(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let text = match a.param_str("vcf").filter(|v| !v.trim().is_empty()) {
        Some(t) => t,
        None => {
            let p = a.param_str("path").ok_or_else(|| ToolError::new("path or vcf required"))?;
            let bytes = home::read(&user_home(), &p, 64 * 1024 * 1024)?;
            String::from_utf8_lossy(&bytes).into_owned()
        }
    };
    let rep = ops::import(ctx.db()?, USER, &text, a.param_str("account").as_deref())?;
    if rep.created + rep.updated > 0 {
        changed();
    }
    let mut data = rep.to_json();
    if let Some(Value::Array(ids)) = data.get_mut("contact_ids") {
        ids.truncate(50);
    }
    Ok(data)
}

fn export(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let db = ctx.db()?;
    let mut ids = id_list(a, "contact_ids");
    if let Some(one) = a.param_str("contact_id") {
        ids.push(one);
    }
    let contacts = if !ids.is_empty() {
        ids.iter().map(|id| store::resolve(db, USER, id)).collect::<Result<Vec<_>, _>>()?
    } else if let Some(q) = a.param_str("query").filter(|q| !q.trim().is_empty()) {
        store::search(db, USER, &q, 100_000)?
    } else {
        ops::select(db, USER, &[], a.param_str("group").as_deref())?
    };
    if contacts.is_empty() {
        return Err(ToolError::new("no contacts to export"));
    }
    let version = vcard::Version::parse(&a.param_str("version").unwrap_or_default());
    let text = ops::export(db, USER, &contacts, version)?;
    let path = a
        .param_str("path")
        .filter(|p| !p.trim().is_empty())
        .map(|p| if p.to_lowercase().ends_with(".vcf") { p } else { format!("{}/{}", p.trim_end_matches('/'), ops::export_filename(&contacts)) })
        .unwrap_or_else(|| format!("Documents/{}", ops::export_filename(&contacts)));
    let saved = home::write(&user_home(), &path, text.as_bytes())?;
    Ok(json!({ "path": saved, "count": contacts.len(), "version": if version == vcard::Version::V4 { "4.0" } else { "3.0" } }))
}

fn birthdays(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let today = chrono::Local::now().date_naive();
    let from = birthdays::parse_day(&a.param_str("from").unwrap_or_default(), today)?;
    let to = match a.param_str("to").filter(|t| !t.trim().is_empty()) {
        Some(t) => birthdays::parse_day(&t, today)?,
        None => from + chrono::Duration::days(a.param_u32("days").unwrap_or(30).min(731) as i64),
    };
    let mut rows = ops::birthdays_between(ctx.db()?, USER, from, to)?;
    for r in rows.iter_mut() {
        if let Some(o) = r.as_object_mut() {
            o.remove("photo_url");
        }
    }
    Ok(json!({
        "from": from.format("%Y-%m-%d").to_string(),
        "to": to.format("%Y-%m-%d").to_string(),
        "count": rows.len(),
        "birthdays": rows,
    }))
}

fn groups(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let db = ctx.db()?;
    let action = a.param_str("action").unwrap_or_else(|| "list".into()).to_lowercase();
    let group = a.param_str("group").unwrap_or_default();
    let changed_n = match action.as_str() {
        "list" => 0,
        "add" | "remove" => {
            let ids = id_list(a, "contact_ids").iter().map(|id| store::resolve(db, USER, id).map(|c| c.id)).collect::<Result<Vec<_>, _>>()?;
            if ids.is_empty() {
                return Err(ToolError::new("contact_ids required"));
            }
            store::assign_group(db, USER, &ids, &group, action == "add")?
        }
        "rename" => {
            let to = a.param_str("to").unwrap_or_default();
            if to.trim().is_empty() {
                return Err(ToolError::new("to required"));
            }
            store::rename_group(db, USER, &group, &to)?
        }
        "delete" => store::rename_group(db, USER, &group, "")?,
        other => return Err(ToolError::new(format!("unknown action \"{other}\""))),
    };
    if changed_n > 0 {
        changed();
    }
    let groups: Vec<Value> = store::groups(db, USER)?.into_iter().map(|(n, c)| json!({ "name": n, "count": c })).collect();
    Ok(json!({ "action": action, "changed": changed_n, "groups": groups }))
}

fn duplicates(ctx: &Ctx, _: &Value) -> Result<Value, ToolError> {
    let mut groups = dupes::suggestions(&store::list(ctx.db()?, USER)?);
    let total = groups.len();
    groups.truncate(30);
    for g in groups.iter_mut() {
        if let Some(Value::Array(cs)) = g.get_mut("contacts") {
            for c in cs.iter_mut() {
                if let Some(o) = c.as_object_mut() {
                    o.remove("photo_url");
                }
            }
        }
    }
    Ok(json!({ "groups": groups, "count": total }))
}

fn merge(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let db = ctx.db()?;
    let ids = id_list(a, "contact_ids").iter().map(|id| store::resolve(db, USER, id).map(|c| c.id)).collect::<Result<Vec<_>, _>>()?;
    let c = ops::merge(db, USER, &ids)?;
    changed();
    Ok(c.to_tool_json())
}

fn sync(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let db = ctx.db()?;
    let accounts = match a.param_str("account").filter(|s| !s.trim().is_empty()) {
        Some(acc) => vec![carddav::account(db, USER, &acc)?],
        None => carddav::accounts(db, USER)?,
    };
    if accounts.is_empty() {
        return Ok(json!({ "accounts": [], "count": 0 }));
    }
    // The HTTP client is async: a small runtime for the length of the call, as
    // the window's sync thread does.
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let mut out = Vec::new();
    for acc in &accounts {
        let r = rt.block_on(carddav::sync(db, USER, acc));
        let mut row = carddav::account(db, USER, &acc.id)?.to_json(db, USER);
        row["sync"] = r.map(|r| r.to_json()).unwrap_or_else(|e| json!({ "error": e.to_string() }));
        if let Some(o) = row.as_object_mut() {
            o.remove("url");
            o.remove("addressbook_url");
        }
        out.push(row);
    }
    changed();
    Ok(json!({ "accounts": out, "count": out.len() }))
}

fn settings(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let db = ctx.db()?;
    let mut st = store::settings(db, USER)?;
    let before = (st.birthday_reminders, st.sort_order.clone());
    if let Some(b) = a.param_bool("birthday_reminders") {
        st.birthday_reminders = b;
    }
    if let Some(o) = a.param_str("sort_order") {
        st.sort_order = o;
    }
    store::save_settings(db, USER, &st)?;
    if before != (st.birthday_reminders, st.sort_order.clone()) {
        changed();
    }
    Ok(store::settings_json(&store::settings(db, USER)?))
}
