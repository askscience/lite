//! Today's birthdays as notifications: `lite-contacts --check-birthdays`,
//! run by lite-notifications every hour ([docs/notifications.md]). Like
//! LiteAura's announcer (`announcer.rs`): from [`ANNOUNCE_HOUR`] local time on,
//! each birthday of the day is claimed for the year (so it is announced once),
//! posted to the notification daemon, and released again when no daemon took
//! it, to be announced at the next run. A click opens the contact.

use chrono::{Datelike, Local, Timelike};
use lite_compat::Db;
use lite_contacts_core::{ops, store};
use lite_ui::i18n;
use serde_json::{json, Value};

use crate::{t, APP, USER};

/// Birthdays are announced from this local hour on, not at midnight.
pub const ANNOUNCE_HOUR: u32 = 8;

/// The notification for one row of `ops::due_birthdays`.
pub fn notification(row: &Value, year: i32) -> Value {
    let name = row["name"].as_str().unwrap_or_default();
    let id = row["contact_id"].as_str().unwrap_or_default();
    let body = match row["age"].as_i64() {
        Some(age) => i18n::tp("plugin.contacts.notify.birthdayAge", age, &[("name", name)]),
        None => i18n::tf("plugin.contacts.notify.birthdayBody", &[("name", name)]),
    };
    json!({
        "app": APP,
        "icon": "ui/gift",
        "title": t("plugin.contacts.notify.birthdayTitle"),
        "body": body,
        "open": format!("open {id}"),
        "key": format!("birthday:{id}:{year}"),
    })
}

/// Announces what is due; the exit status.
pub fn run(db: &Db) -> i32 {
    let now = Local::now();
    if now.hour() < ANNOUNCE_HOUR {
        return 0;
    }
    let today = now.date_naive();
    let due = match ops::due_birthdays(db, USER, today) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{APP}: birthdays: {e}");
            return 1;
        }
    };
    for row in due {
        let n = notification(&row, today.year());
        if !lite_core::bus::send("lite-notifications", &format!("notify {n}")) {
            // Nobody to show it: announced at the next run instead.
            let id = row["contact_id"].as_str().unwrap_or_default();
            let _ = store::release_birthday(db, USER, id, &today.year().to_string());
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_whose_birthday_and_opens_the_contact() {
        lite_ui::i18n::load_str(include_str!("../i18n/en.json"), None);
        let n = notification(&json!({"name": "Anna Verdi", "contact_id": "c1", "age": 30}), 2026);
        assert_eq!(n["body"], "Anna Verdi turns 30");
        assert_eq!(n["open"], "open c1");
        assert_eq!(n["key"], "birthday:c1:2026");
        let n = notification(&json!({"name": "Anna", "contact_id": "c2", "age": null}), 2026);
        assert_eq!(n["body"], "It is Anna's birthday");
    }
}
