//! New-mail notifications.
//!
//! LiteAura raised a desktop notification when the change poll saw new
//! mail: the sender and the subject for one message, "3 new messages in
//! you@example.com" for several; a click opened that message (or the folder
//! they landed in). Lite has no notification service yet, so this module
//! builds the same notification and hands it to the session bus under the
//! name a service would take (`lite-notifications`, one JSON datagram);
//! nothing listens there today and the send is a no-op. When the service
//! exists, only `deliver` changes. The `open` field is the command the
//! service gives back to `lite-mail` on a click (`open <account> <folder>
//! <id>`, the same one the widget sends).

use lite_ui::i18n;
use serde_json::{json, Value as Json};

use crate::{t, APP};

/// The bus name a notification service would take.
pub const SERVICE: &str = "lite-notifications";

/// One new message as `lite_mail_core::sync::changes` lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct NewMail {
    pub account_id: String,
    pub folder: String,
    pub id: String,
    pub from: String,
    pub subject: String,
}

impl NewMail {
    pub fn from_json(v: &Json) -> NewMail {
        let s = |k: &str| match &v[k] {
            Json::String(x) => x.clone(),
            Json::Number(n) => n.to_string(),
            _ => String::new(),
        };
        NewMail { account_id: s("account_id"), folder: s("folder"), id: s("id"), from: s("from"), subject: s("subject") }
    }
}

/// The notification for `list` (None when empty); `where_` names the mailbox.
pub fn build(list: &[NewMail], where_: &str) -> Option<Json> {
    let first = list.first()?;
    let (title, body, open) = if list.len() == 1 {
        let title = if first.from.trim().is_empty() { t("plugin.mail.notify.title").to_string() } else { first.from.clone() };
        let body = if first.subject.trim().is_empty() { t("plugin.mail.list.noSubject").to_string() } else { first.subject.clone() };
        (title, body, format!("open {} {} {}", first.account_id, first.folder, first.id))
    } else {
        let n = list.len() as i64;
        let body = i18n::tp("plugin.mail.notify.newMail", n, &[("count", &n.to_string()), ("where", where_)]);
        (t("plugin.mail.notify.title").to_string(), body, format!("folder {} {}", first.account_id, first.folder))
    };
    Some(json!({ "app": APP, "icon": "ui/mail", "title": title, "body": body, "open": open, "urgency": "normal" }))
}

/// Hands the notification to the service (when one runs).
pub fn deliver(n: &Json) -> bool {
    lite_core::bus::send(SERVICE, &format!("notify {n}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mail(i: u32) -> NewMail {
        NewMail { account_id: "a".into(), folder: "INBOX".into(), id: i.to_string(), from: "Ann <ann@x.org>".into(), subject: format!("S{i}") }
    }

    #[test]
    fn one_message_names_its_sender_and_several_are_counted() {
        lite_ui::i18n::load_str(include_str!("../i18n/en.json"), None);
        assert!(build(&[], "me").is_none());
        let one = build(&[mail(7)], "me@x.org").unwrap();
        assert_eq!(one["title"], "Ann <ann@x.org>");
        assert_eq!(one["body"], "S7");
        assert_eq!(one["open"], "open a INBOX 7");
        let many = build(&[mail(1), mail(2), mail(3)], "me@x.org").unwrap();
        assert!(many["body"].as_str().unwrap().contains('3'));
        assert_eq!(many["open"], "folder a INBOX");
    }
}
