//! What the window shows, read from the core's JSON: accounts (never their
//! passwords: the core's `account_json` leaves them out), folders and their
//! roles, list rows; and the labels and dates LiteAura's window formats.

use chrono::{DateTime, Datelike, Local, Utc};
use lite_mail_core::cache::{self, Folder};
use lite_ui::i18n;
use serde_json::Value as Json;

use crate::t;

/// A mail account as the window knows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AccountInfo {
    pub id: String,
    pub label: String,
    pub email: String,
    pub provider: String,
    pub verified: bool,
    pub last_error: String,
    pub signature_text: String,
    pub signature_html: String,
}

fn s(v: &Json, k: &str) -> String {
    v.get(k).and_then(Json::as_str).unwrap_or("").to_string()
}

impl AccountInfo {
    pub fn from_json(v: &Json) -> AccountInfo {
        AccountInfo {
            id: s(v, "id"),
            label: s(v, "label"),
            email: s(v, "email"),
            provider: s(v, "provider"),
            verified: v["verified"].as_bool().unwrap_or(false),
            last_error: s(v, "last_error"),
            signature_text: s(v, "signature_text"),
            signature_html: s(v, "signature_html"),
        }
    }

    /// The name shown: the label, else the address.
    pub fn name(&self) -> &str {
        if self.label.trim().is_empty() {
            &self.email
        } else {
            &self.label
        }
    }
}

/// The special folders of an account (by SPECIAL-USE, else by usual names).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Roles {
    pub archive: Option<String>,
    pub trash: Option<String>,
    pub drafts: Option<String>,
    pub sent: Option<String>,
    pub junk: Option<String>,
}

impl Roles {
    pub fn of(folders: &[Folder]) -> Roles {
        Roles {
            archive: cache::folder_for_role(folders, "\\Archive"),
            trash: cache::folder_for_role(folders, "\\Trash"),
            drafts: cache::folder_for_role(folders, "\\Drafts"),
            sent: cache::folder_for_role(folders, "\\Sent"),
            junk: cache::folder_for_role(folders, "\\Junk"),
        }
    }

    /// The role of `folder` ("" for none; "starred" for the starred view).
    pub fn role(&self, folder: &str) -> &'static str {
        let is = |r: &Option<String>| r.as_deref() == Some(folder);
        if folder == cache::STARRED {
            "starred"
        } else if is(&self.sent) {
            "sent"
        } else if is(&self.drafts) {
            "drafts"
        } else if is(&self.trash) {
            "trash"
        } else if is(&self.archive) {
            "archive"
        } else if is(&self.junk) {
            "junk"
        } else {
            ""
        }
    }

    /// Whether `folder` is the Drafts folder (by role or by name).
    pub fn is_drafts(&self, folder: &str) -> bool {
        self.role(folder) == "drafts" || matches!(folder.to_lowercase().as_str(), "draft" | "drafts" | "bozze")
    }

    pub fn is_trash(&self, folder: &str) -> bool {
        self.role(folder) == "trash" || matches!(folder.to_lowercase().as_str(), "trash" | "deleted" | "bin" | "cestino")
    }
}

/// The rail's order: Inbox, then Drafts, Sent, Archive, Junk, Trash, then
/// the rest by name (LiteAura's `sortFolders`).
pub fn sort_folders(list: &mut [Folder], roles: &Roles) {
    let rank = |n: &str| -> u8 {
        let l = n.to_lowercase();
        match roles.role(n) {
            _ if l == "inbox" => 0,
            "drafts" => 2,
            "sent" => 3,
            "archive" => 4,
            "junk" => 5,
            "trash" => 6,
            _ if l == "drafts" => 2,
            _ if l == "sent" => 3,
            _ if l == "trash" => 6,
            _ => 7,
        }
    };
    list.sort_by(|a, b| rank(&a.name).cmp(&rank(&b.name)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
}

/// A folder's name as shown (LiteAura's `folderLabel`).
pub fn folder_label(name: &str) -> String {
    if name == cache::STARRED {
        return t("plugin.mail.folder.starred").to_string();
    }
    let key = match name.to_lowercase().as_str() {
        "inbox" => "plugin.mail.folder.inbox",
        "sent" | "sent mail" | "sent items" => "plugin.mail.folder.sent",
        "draft" | "drafts" | "bozze" => "plugin.mail.folder.drafts",
        "trash" | "deleted" | "bin" | "cestino" => "plugin.mail.folder.trash",
        "archive" => "plugin.mail.folder.archive",
        "junk" | "posta indesiderata" => "plugin.mail.folder.junk",
        "spam" => "plugin.mail.folder.spam",
        _ => return name.to_string(),
    };
    t(key).to_string()
}

/// "12 messages", or "No messages".
pub fn messages_label(count: i64) -> String {
    if count > 0 {
        i18n::tp("plugin.mail.folder.messages", count, &[("count", &count.to_string())])
    } else {
        t("plugin.mail.folder.noMessages").to_string()
    }
}

/// One row of the message list (a message, or a conversation's newest).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub id: String,
    /// The folder the message lives in (the starred view mixes them).
    pub folder: String,
    pub subject: String,
    pub from: String,
    /// The sender's address, for the avatar and the address book.
    pub from_email: String,
    pub from_name: String,
    pub snippet: String,
    pub date: String,
    pub seen: bool,
    pub flagged: bool,
    pub answered: bool,
    pub has_attachment: bool,
    pub thread_id: String,
    pub thread_count: i64,
    pub thread_unread: i64,
    pub thread_flagged: bool,
}

impl Row {
    pub fn from_json(v: &Json) -> Row {
        let first = v["from_addresses"].as_array().and_then(|a| a.first());
        let from_email = first.map(|f| s(f, "email")).unwrap_or_default();
        let from_name = first.map(|f| s(f, "name")).unwrap_or_default();
        let mut from = from_name.clone();
        if from.trim().is_empty() {
            from = if from_email.is_empty() { s(v, "from") } else { from_email.clone() };
        }
        Row {
            id: match &v["id"] {
                Json::String(x) => x.clone(),
                Json::Number(n) => n.to_string(),
                _ => String::new(),
            },
            folder: s(v, "folder"),
            subject: s(v, "subject"),
            from,
            from_email,
            from_name,
            snippet: s(v, "snippet"),
            date: s(v, "date"),
            seen: v["seen"].as_bool().unwrap_or(true),
            flagged: v["flagged"].as_bool().unwrap_or(false),
            answered: v["answered"].as_bool().unwrap_or(false),
            has_attachment: v["has_attachment"].as_bool().unwrap_or(false),
            thread_id: s(v, "thread_id"),
            thread_count: v["thread_count"].as_i64().unwrap_or(0),
            thread_unread: v["thread_unread"].as_i64().unwrap_or(0),
            thread_flagged: v["thread_flagged"].as_bool().unwrap_or(false),
        }
    }

    /// Unread, or a conversation with unread messages.
    pub fn unread(&self) -> bool {
        !self.seen || self.thread_unread > 0
    }

    pub fn starred(&self) -> bool {
        self.flagged || self.thread_flagged
    }

    pub fn key(&self) -> (String, String) {
        (self.folder.clone(), self.id.clone())
    }
}

fn parse_time(iso: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(iso.trim()).ok().map(|d| d.with_timezone(&Utc))
}

fn month(m: u32) -> String {
    t("plugin.mail.date.months").split(',').nth(m as usize - 1).unwrap_or("").trim().to_string()
}

/// A row's time: the hour today, else the day (LiteAura's `fmtWhen`).
pub fn format_when(iso: &str, now: DateTime<Utc>) -> String {
    let Some(t) = parse_time(iso) else { return String::new() };
    let d = t.with_timezone(&Local);
    let today = now.with_timezone(&Local);
    if d.date_naive() == today.date_naive() {
        return d.format("%H:%M").to_string();
    }
    let (day, mon) = (d.day().to_string(), month(d.month()));
    if d.year() == today.year() {
        i18n::tf("plugin.mail.date.short", &[("day", &day), ("month", &mon)])
    } else {
        i18n::tf("plugin.mail.date.year", &[("day", &day), ("month", &mon), ("year", &d.year().to_string())])
    }
}

/// The full date of the reader (LiteAura's `fmtDate`).
pub fn format_full_date(iso: &str) -> String {
    let Some(t) = parse_time(iso) else { return iso.to_string() };
    let d = t.with_timezone(&Local);
    i18n::tf(
        "plugin.mail.date.full",
        &[("day", &d.day().to_string()), ("month", &month(d.month())), ("year", &d.year().to_string()), ("time", &d.format("%H:%M").to_string())],
    )
}

/// "12.3 KB" (LiteAura's `fmtSize`).
pub fn format_size(n: u64) -> String {
    match n {
        0 => String::new(),
        n if n < 1024 => format!("{n} B"),
        n if n < 1024 * 1024 => format!("{:.1} KB", n as f64 / 1024.0),
        n => format!("{:.1} MB", n as f64 / (1024.0 * 1024.0)),
    }
}

/// The addresses of a JSON list of strings, joined.
pub fn joined(v: &Json) -> String {
    v.as_array().map(|a| a.iter().filter_map(Json::as_str).collect::<Vec<_>>().join(", ")).unwrap_or_default()
}

/// The JSON list of strings as a vector.
pub fn strings(v: &Json) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

/// The step after `current` in a list of `len` (j/k), clamped.
pub fn step_index(current: Option<usize>, step: i32, len: usize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    Some(match current {
        None if step > 0 => 0,
        None => len - 1,
        Some(i) => (i as i64 + step as i64).clamp(0, len as i64 - 1) as usize,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rows_take_the_sender_name_or_address() {
        let r = Row::from_json(&json!({ "id": "7", "folder": "INBOX", "from": "Ann <ann@x.org>", "from_addresses": [{ "name": "Ann", "email": "ann@x.org" }], "seen": false, "thread_unread": 0 }));
        assert_eq!((r.from.as_str(), r.from_email.as_str()), ("Ann", "ann@x.org"));
        assert!(r.unread());
        let r = Row::from_json(&json!({ "id": 9, "from": "bob@x.org", "from_addresses": [{ "name": "", "email": "bob@x.org" }], "seen": true, "thread_unread": 2 }));
        assert_eq!(r.id, "9");
        assert_eq!(r.from, "bob@x.org");
        assert!(r.unread(), "a conversation with unread mail is unread");
    }

    #[test]
    fn roles_and_order_of_the_rail() {
        let f = |n: &str, u: &str| Folder { name: n.into(), special_use: u.into(), total: 0, unread: 0 };
        let mut list = vec![f("Zeta", ""), f("[Gmail]/Trash", "\\Trash"), f("INBOX", ""), f("Sent Items", "\\Sent"), f("Alpha", "")];
        let roles = Roles::of(&list);
        assert_eq!(roles.trash.as_deref(), Some("[Gmail]/Trash"));
        sort_folders(&mut list, &roles);
        let names: Vec<&str> = list.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["INBOX", "Sent Items", "[Gmail]/Trash", "Alpha", "Zeta"]);
        assert!(roles.is_trash("[Gmail]/Trash"));
        assert_eq!(roles.role(cache::STARRED), "starred");
    }

    #[test]
    fn sizes_and_steps() {
        assert_eq!(format_size(0), "");
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(2048), "2.0 KB");
        assert_eq!(step_index(None, 1, 3), Some(0));
        assert_eq!(step_index(Some(2), 1, 3), Some(2));
        assert_eq!(step_index(Some(0), -1, 3), Some(0));
        assert_eq!(step_index(None, 1, 0), None);
    }
}
