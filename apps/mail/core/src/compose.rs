//! Replies and forwards: recipients (reply / reply all), subject, threading
//! headers and the quoted original. Shared by the window (`/api/mail/reply`)
//! and the assistant (`mail_reply`), so both answer a message the same way.

use serde_json::{json, Value as Json};
use lite_compat::db::Db;
use lite_compat::errors::AppError;

use crate::cache;
use crate::mail::{self, Account};

/// Most Message-IDs kept in a `References` header (the root plus the most
/// recent ones, as RFC 5322 §3.6.4 suggests trimming long chains).
const MAX_REFERENCES: usize = 20;

fn addr_email(v: &Json) -> String {
    v.get("email").and_then(Json::as_str).unwrap_or("").trim().to_string()
}

fn addr_display(v: &Json) -> String {
    let email = addr_email(v);
    let name = v.get("name").and_then(Json::as_str).unwrap_or("").trim();
    if name.is_empty() || name.eq_ignore_ascii_case(&email) {
        email
    } else if name.contains([',', ';', '"', '<', '>', '@']) {
        format!("\"{}\" <{email}>", name.replace('"', ""))
    } else {
        format!("{name} <{email}>")
    }
}

fn addrs(msg: &Json, key: &str) -> Vec<Json> {
    msg.get(key).and_then(Json::as_array).cloned().unwrap_or_default()
}

/// Reply recipients for `msg` (the cached/parsed message shape).
///
/// - To: the Reply-To addresses, else the sender. When the user sent the
///   original (a message from Sent), the reply goes to its recipients.
/// - Cc (reply all only): everyone else on To and Cc.
///
/// The user's own addresses never appear, and nobody appears twice
/// (addresses compare case-insensitively).
pub fn reply_recipients(msg: &Json, own: &[String], all: bool) -> (Vec<String>, Vec<String>) {
    let is_own = |e: &str| own.iter().any(|o| o.eq_ignore_ascii_case(e));
    let from = addrs(msg, "from_addresses");
    let reply_to = addrs(msg, "reply_to_addresses");
    let to_list = addrs(msg, "to_addresses");
    let cc_list = addrs(msg, "cc_addresses");
    let from_me = from.iter().any(|a| is_own(&addr_email(a)));

    let primary: Vec<Json> = if from_me {
        to_list.clone()
    } else if !reply_to.is_empty() {
        reply_to
    } else {
        from.clone()
    };

    let mut seen: Vec<String> = Vec::new();
    let mut take = |list: &[Json], out: &mut Vec<String>| {
        for a in list {
            let e = addr_email(a);
            if e.is_empty() || is_own(&e) || seen.iter().any(|s| s.eq_ignore_ascii_case(&e)) {
                continue;
            }
            seen.push(e);
            out.push(addr_display(a));
        }
    };
    let mut to = Vec::new();
    take(&primary, &mut to);
    // Replying to your own message with nobody else on it: back to yourself.
    if to.is_empty() && from_me {
        to = from.iter().map(addr_display).filter(|s| !s.is_empty()).take(1).collect();
    }
    let mut cc = Vec::new();
    if all {
        let mut rest = Vec::new();
        if !from_me {
            rest.extend(to_list);
            // The sender, when Reply-To pointed elsewhere (a list).
            rest.extend(from);
        }
        rest.extend(cc_list);
        take(&rest, &mut cc);
    }
    (to, cc)
}

/// Strip any run of reply/forward prefixes ("Re:", "RE:", "Fwd:", "Fw:",
/// "R:", "AW:", "SV:", "I:" ...) and add one.
pub fn prefixed_subject(subject: &str, prefix: &str) -> String {
    const PREFIXES: [&str; 10] = ["re", "fwd", "fw", "r", "aw", "sv", "vs", "wg", "tr", "rif"];
    let mut s = subject.trim();
    loop {
        let lower = s.to_ascii_lowercase();
        let hit = PREFIXES.iter().find_map(|p| {
            let rest = lower.strip_prefix(p)?;
            let rest = rest.trim_start_matches(|c: char| c == '[' || c.is_ascii_digit() || c == ']');
            rest.strip_prefix(':').map(|r| s.len() - r.len())
        });
        match hit {
            Some(cut) => s = s[cut..].trim_start(),
            None => break,
        }
    }
    format!("{prefix} {s}").trim_end().to_string()
}

/// `References` for an answer to `msg`: its own references plus its id.
pub fn references_for(msg: &Json) -> Vec<String> {
    let mut refs: Vec<String> = msg
        .get("references")
        .and_then(Json::as_array)
        .map(|a| a.iter().filter_map(Json::as_str).map(String::from).collect())
        .unwrap_or_default();
    let parent = msg.get("in_reply_to").and_then(Json::as_str).unwrap_or("");
    if refs.is_empty() && !parent.is_empty() {
        refs.push(parent.to_string());
    }
    if let Some(id) = msg.get("message_id").and_then(Json::as_str).filter(|s| !s.is_empty()) {
        if !refs.iter().any(|r| r.eq_ignore_ascii_case(id)) {
            refs.push(id.to_string());
        }
    }
    if refs.len() > MAX_REFERENCES {
        let root = refs[0].clone();
        let tail: Vec<String> = refs[refs.len() - (MAX_REFERENCES - 1)..].to_vec();
        refs = std::iter::once(root).chain(tail).collect();
    }
    refs
}

/// The original as a plain-text quote ("> " lines under an attribution).
pub fn quote_text(msg: &Json) -> String {
    let from = msg.get("from").and_then(Json::as_array).and_then(|a| a.first()).and_then(Json::as_str).unwrap_or("");
    let date = msg.get("date").and_then(Json::as_str).unwrap_or("");
    let body = msg.get("text").and_then(Json::as_str).unwrap_or("").trim_end();
    let quoted: String = body.lines().map(|l| if l.is_empty() { ">".to_string() } else { format!("> {l}") }).collect::<Vec<_>>().join("\n");
    let who = if date.is_empty() { format!("{from} wrote:") } else { format!("On {date}, {from} wrote:") };
    format!("{who}\n{quoted}")
}

/// A cached message (body included), fetched and cached once when missing.
pub async fn load_message(db: &Db, user_id: &str, a: &Account, folder: &str, id: &str) -> Result<Json, AppError> {
    let cached = cache::get(db, user_id, &a.id, folder, id)?;
    match cached {
        Some(m) if cache::has_body(&m) => Ok(m),
        stale => match mail::get_message(user_id, a.clone(), folder.to_string(), id.to_string()).await {
            Ok(m) => {
                cache::upsert_message(db, user_id, &a.id, folder, id, &m)?;
                Ok(cache::get(db, user_id, &a.id, folder, id)?.unwrap_or(m))
            }
            Err(e) => stale.ok_or(e),
        },
    }
}

/// What kind of answer to prepare.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Reply,
    ReplyAll,
    Forward,
}

impl Mode {
    pub fn parse(s: Option<&str>, all: bool) -> Self {
        match s.unwrap_or("").to_ascii_lowercase().as_str() {
            "forward" | "fwd" => Mode::Forward,
            "reply_all" | "replyall" | "all" => Mode::ReplyAll,
            _ if all => Mode::ReplyAll,
            _ => Mode::Reply,
        }
    }
}

/// Prepare a reply / reply all / forward of a cached message: recipients,
/// subject, threading headers, the original for quoting, and a plain-text
/// body (`body`) with the English quote for the assistant.
pub async fn prepare(db: &Db, user_id: &str, a: &Account, folder: &str, id: &str, mode: Mode) -> Result<Json, AppError> {
    let folder = cache::canon_folder(folder);
    let msg = load_message(db, user_id, a, &folder, id).await?;
    let own = {
        let mut o = mail::own_addresses(db, user_id)?;
        o.push(a.email.to_ascii_lowercase());
        o
    };
    let subject = msg.get("subject").and_then(Json::as_str).unwrap_or("");
    let references = references_for(&msg);
    let message_id = msg.get("message_id").and_then(Json::as_str).unwrap_or("").to_string();
    let (to, cc, subj, in_reply_to) = match mode {
        Mode::Forward => (Vec::new(), Vec::new(), prefixed_subject(subject, "Fwd:"), String::new()),
        m => {
            let (to, cc) = reply_recipients(&msg, &own, m == Mode::ReplyAll);
            (to, cc, prefixed_subject(subject, "Re:"), message_id.clone())
        }
    };
    let quote = quote_text(&msg);
    Ok(json!({
        "mode": match mode { Mode::Reply => "reply", Mode::ReplyAll => "reply_all", Mode::Forward => "forward" },
        "account": a.email,
        "account_id": a.id,
        "to": to,
        "cc": cc,
        "subject": subj,
        "in_reply_to": in_reply_to,
        "references": references,
        "reply_folder": folder,
        "reply_uid": id,
        "thread_id": msg.get("thread_id").cloned().unwrap_or(Json::Null),
        "original": {
            "id": id,
            "folder": folder,
            "from": msg.get("from").cloned().unwrap_or_else(|| json!([])),
            "to": msg.get("to").cloned().unwrap_or_else(|| json!([])),
            "cc": msg.get("cc").cloned().unwrap_or_else(|| json!([])),
            "date": msg.get("date").cloned().unwrap_or(Json::Null),
            "subject": subject,
            "text": msg.get("text").cloned().unwrap_or_else(|| json!("")),
            "attachments": msg.get("attachments").cloned().unwrap_or_else(|| json!([])),
        },
        "quote": quote,
    }))
}

/// Threading headers for a send that answers (or forwards) a cached
/// message: `(in_reply_to, references)`.
pub async fn threading_for(db: &Db, user_id: &str, a: &Account, folder: &str, id: &str, forward: bool) -> Result<(Option<String>, Vec<String>), AppError> {
    let msg = load_message(db, user_id, a, &cache::canon_folder(folder), id).await?;
    let refs = references_for(&msg);
    let parent = msg.get("message_id").and_then(Json::as_str).filter(|s| !s.is_empty()).map(String::from);
    Ok((if forward { None } else { parent }, refs))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(name: &str, email: &str) -> Json {
        json!({ "name": name, "email": email })
    }

    #[test]
    fn reply_all_dedupes_and_leaves_out_own_addresses() {
        let msg = json!({
            "from_addresses": [a("Ann", "ann@x.com")],
            "to_addresses": [a("Me", "ME@mine.com"), a("Bob", "bob@x.com"), a("", "ann@x.com")],
            "cc_addresses": [a("Carl", "carl@x.com"), a("Bob again", "BOB@x.com"), a("", "me2@mine.com")],
        });
        let own = vec!["me@mine.com".to_string(), "me2@mine.com".to_string()];
        let (to, cc) = reply_recipients(&msg, &own, true);
        assert_eq!(to, vec!["Ann <ann@x.com>"]);
        assert_eq!(cc, vec!["Bob <bob@x.com>", "Carl <carl@x.com>"]);
        let (to, cc) = reply_recipients(&msg, &own, false);
        assert_eq!(to, vec!["Ann <ann@x.com>"]);
        assert!(cc.is_empty());
    }

    #[test]
    fn reply_to_header_wins_and_own_sent_mail_replies_to_its_recipients() {
        let list = json!({
            "from_addresses": [a("Ann", "ann@x.com")],
            "reply_to_addresses": [a("List", "list@x.com")],
            "to_addresses": [a("", "list@x.com")],
        });
        let (to, cc) = reply_recipients(&list, &[], true);
        assert_eq!(to, vec!["List <list@x.com>"]);
        assert_eq!(cc, vec!["Ann <ann@x.com>"]);

        let sent = json!({
            "from_addresses": [a("Me", "me@mine.com")],
            "to_addresses": [a("Bob", "bob@x.com")],
            "cc_addresses": [a("Carl", "carl@x.com")],
        });
        let (to, cc) = reply_recipients(&sent, &["me@mine.com".into()], true);
        assert_eq!(to, vec!["Bob <bob@x.com>"]);
        assert_eq!(cc, vec!["Carl <carl@x.com>"]);
    }

    #[test]
    fn subjects_get_one_prefix() {
        assert_eq!(prefixed_subject("Plan", "Re:"), "Re: Plan");
        assert_eq!(prefixed_subject("RE: Re: Plan", "Re:"), "Re: Plan");
        assert_eq!(prefixed_subject("Fwd: R: plan", "Re:"), "Re: plan");
        assert_eq!(prefixed_subject("Re[2]: plan", "Fwd:"), "Fwd: plan");
        assert_eq!(prefixed_subject("Reunion", "Re:"), "Re: Reunion");
        assert_eq!(prefixed_subject("", "Re:"), "Re:");
    }

    #[test]
    fn references_chain_ends_with_the_parent() {
        let msg = json!({ "message_id": "c@x", "references": ["a@x", "b@x"], "in_reply_to": "b@x" });
        assert_eq!(references_for(&msg), vec!["a@x", "b@x", "c@x"]);
        let only_parent = json!({ "message_id": "c@x", "references": [], "in_reply_to": "b@x" });
        assert_eq!(references_for(&only_parent), vec!["b@x", "c@x"]);
        let long: Vec<String> = (0..30).map(|i| format!("{i}@x")).collect();
        let msg = json!({ "message_id": "z@x", "references": long });
        let refs = references_for(&msg);
        assert_eq!(refs.len(), MAX_REFERENCES);
        assert_eq!(refs[0], "0@x");
        assert_eq!(refs.last().unwrap(), "z@x");
    }

    #[test]
    fn quotes_prefix_every_line() {
        let msg = json!({ "from": ["Ann <ann@x.com>"], "date": "2026-01-02T10:00:00Z", "text": "one\n\ntwo\n" });
        assert_eq!(quote_text(&msg), "On 2026-01-02T10:00:00Z, Ann <ann@x.com> wrote:\n> one\n>\n> two");
    }
}
