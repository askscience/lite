//! Operations shared by the routes and the agent tools, so the window and
//! the assistant do exactly the same thing.

use chrono::NaiveDate;
use serde_json::{json, Value as Json};
use lite_compat::db::Db;
use lite_compat::errors::AppError;

use crate::model::{Contact, ContactInput};
use crate::{birthdays, carddav, dupes, photo, store, vcard};

fn check_account(db: &Db, user: &str, account: &Option<String>) -> Result<(), AppError> {
    if let Some(a) = account.as_deref().filter(|s| !s.is_empty()) {
        carddav::account(db, user, a)?;
    }
    Ok(())
}

/// Create a contact from loose JSON (window form or tool params).
pub fn create(db: &Db, user: &str, input: &Json) -> Result<Contact, AppError> {
    let input = ContactInput::from_json(input).map_err(AppError::BadRequest)?;
    let mut account = input.account_id.clone();
    check_account(db, user, &account)?;
    if let Some(a) = account.as_deref() {
        account = Some(carddav::account(db, user, a)?.id);
    }
    let mut c = Contact::default();
    c.apply(input).map_err(AppError::BadRequest)?;
    c.account_id = account.filter(|s| !s.is_empty());
    if c.is_blank() {
        return Err(AppError::BadRequest("a contact needs a name, a company, an email or a phone".into()));
    }
    store::insert(db, user, &mut c)?;
    Ok(c)
}

/// Update the fields present in `input`. Lists replace the stored lists;
/// `add_emails` / `add_phones` / `add_groups` append instead.
pub fn update(db: &Db, user: &str, id: &str, input: &Json) -> Result<Contact, AppError> {
    let mut c = store::require(db, user, id)?;
    let mut parsed = ContactInput::from_json(input).map_err(AppError::BadRequest)?;
    let account = parsed.account_id.take();
    for (key, slot) in [("add_emails", 0), ("add_phones", 1)] {
        if let Some(extra) = input.get(key) {
            let more = ContactInput::from_json(&json!({ "emails": extra })).map_err(AppError::BadRequest)?.emails.unwrap_or_default();
            let base = if slot == 0 { parsed.emails.take().unwrap_or_else(|| c.emails.clone()) } else { parsed.phones.take().unwrap_or_else(|| c.phones.clone()) };
            let joined = base.into_iter().chain(more).collect();
            if slot == 0 { parsed.emails = Some(joined) } else { parsed.phones = Some(joined) }
        }
    }
    if let Some(extra) = input.get("add_groups") {
        let more = ContactInput::from_json(&json!({ "groups": extra })).map_err(AppError::BadRequest)?.groups.unwrap_or_default();
        let base = parsed.groups.take().unwrap_or_else(|| c.groups.clone());
        parsed.groups = Some(base.into_iter().chain(more).collect());
    }
    if let Some(Json::String(name)) = input.get("name") {
        // An explicit new full name replaces the name parts.
        if parsed.given_name.is_none() && parsed.family_name.is_none() {
            let (g, f) = crate::model::split_name(name);
            parsed.given_name = Some(g);
            parsed.family_name = Some(f);
            parsed.middle_name = Some(String::new());
        }
    }
    c.apply(parsed).map_err(AppError::BadRequest)?;
    if c.is_blank() {
        return Err(AppError::BadRequest("a contact needs a name, a company, an email or a phone".into()));
    }
    store::update(db, user, &c, true)?;
    if let Some(a) = account {
        let target = if a.trim().is_empty() { None } else { Some(carddav::account(db, user, &a)?.id) };
        store::set_account(db, user, &c.id, target.as_deref())?;
    }
    store::require(db, user, id)
}

/// Replace (or clear) a contact's photo from a data URL or raw image bytes.
pub fn set_photo(db: &Db, user: &str, id: &str, bytes: Option<Vec<u8>>) -> Result<Contact, AppError> {
    let jpeg = match bytes {
        Some(b) => Some(photo::normalize(&b)?),
        None => None,
    };
    store::set_photo(db, user, id, jpeg)?;
    store::require(db, user, id)
}

#[derive(Debug, Default)]
pub struct ImportReport {
    pub created: usize,
    pub updated: usize,
    pub skipped: usize,
    pub ids: Vec<String>,
}

impl ImportReport {
    pub fn to_json(&self) -> Json {
        json!({ "created": self.created, "updated": self.updated, "skipped": self.skipped,
                "count": self.created + self.updated, "contact_ids": self.ids })
    }
}

/// Import a .vcf text. A card whose UID is already in the book updates that
/// contact; the others are added (to `account` when given).
pub fn import(db: &Db, user: &str, text: &str, account: Option<&str>) -> Result<ImportReport, AppError> {
    let account = match account.filter(|s| !s.trim().is_empty()) {
        Some(a) => Some(carddav::account(db, user, a)?.id),
        None => None,
    };
    let cards = vcard::parse(text);
    if cards.is_empty() {
        return Err(AppError::BadRequest("no contacts found in the vCard data".into()));
    }
    let mut rep = ImportReport::default();
    // Written quietly and sent to the desktop search in one batch, even when
    // a later card fails.
    let result = import_cards(db, user, cards, account, &mut rep);
    let mut written = Vec::with_capacity(rep.ids.len());
    for id in &rep.ids {
        written.extend(store::get(db, user, id)?);
    }
    crate::search::changed_many(user, &written);
    result.map(|_| rep)
}

fn import_cards(db: &Db, user: &str, cards: Vec<vcard::Card>, account: Option<String>, rep: &mut ImportReport) -> Result<(), AppError> {
    for card in cards.into_iter().take(20_000) {
        let mut c = card.contact;
        let existing = store::find_by_uid(db, user, &c.uid)?;
        match existing {
            Some(cur) => {
                c.id = cur.id.clone();
                c.account_id = cur.account_id.clone();
                let mut probe = c.clone();
                probe.photo_rev = cur.photo_rev;
                probe.has_photo = cur.has_photo;
                probe.created_at = cur.created_at.clone();
                probe.updated_at = cur.updated_at.clone();
                if probe == cur {
                    rep.skipped += 1;
                    continue;
                }
                store::update_quiet(db, user, &c, true)?;
                rep.updated += 1;
            }
            None => {
                c.account_id = account.clone();
                store::insert_quiet(db, user, &mut c)?;
                rep.created += 1;
            }
        }
        if let Some(bytes) = card.photo {
            if let Ok(jpeg) = photo::normalize(&bytes) {
                store::set_photo_quiet(db, user, &c.id, Some(jpeg))?;
            }
        }
        rep.ids.push(c.id);
    }
    Ok(())
}

/// Contacts to export: the ids given, else a group, else everyone.
pub fn select(db: &Db, user: &str, ids: &[String], group: Option<&str>) -> Result<Vec<Contact>, AppError> {
    let all = store::list(db, user)?;
    if !ids.is_empty() {
        return Ok(all.into_iter().filter(|c| ids.contains(&c.id)).collect());
    }
    if let Some(g) = group.filter(|g| !g.trim().is_empty()) {
        let gf = crate::text::fold(g.trim());
        return Ok(all.into_iter().filter(|c| c.groups.iter().any(|x| crate::text::fold(x) == gf)).collect());
    }
    Ok(all)
}

/// The .vcf text of some contacts.
pub fn export(db: &Db, user: &str, contacts: &[Contact], version: vcard::Version) -> Result<String, AppError> {
    let mut out = String::new();
    for c in contacts {
        let photo = if c.has_photo { store::get_photo(db, user, &c.id)? } else { None };
        out.push_str(&vcard::write(c, photo.as_deref(), version));
    }
    Ok(out)
}

/// A file name for an export: the contact's name, or "contacts".
pub fn export_filename(contacts: &[Contact]) -> String {
    let base = if contacts.len() == 1 { contacts[0].display_name() } else { "contacts".into() };
    lite_compat::util::filename_for_title(&base, "vcf", "contacts")
}

/// Merge several contacts into the first one; the others are deleted.
pub fn merge(db: &Db, user: &str, ids: &[String]) -> Result<Contact, AppError> {
    let mut uniq: Vec<String> = Vec::new();
    for id in ids { if !uniq.contains(id) { uniq.push(id.clone()); } }
    if uniq.len() < 2 {
        return Err(AppError::BadRequest("merge needs at least two contact ids".into()));
    }
    let primary = store::require(db, user, &uniq[0])?;
    let mut others = Vec::new();
    for id in &uniq[1..] { others.push(store::require(db, user, id)?); }
    let merged = dupes::merge(&primary, &others);
    store::update(db, user, &merged, true)?;
    if !primary.has_photo {
        if let Some(src) = others.iter().find(|o| o.has_photo) {
            if let Some(bytes) = store::get_photo(db, user, &src.id)? {
                store::set_photo(db, user, &primary.id, Some(bytes))?;
            }
        }
    }
    for o in &others { store::delete(db, user, &o.id)?; }
    store::require(db, user, &primary.id)
}

pub fn birthdays_between(db: &Db, user: &str, from: NaiveDate, to: NaiveDate) -> Result<Vec<Json>, AppError> {
    if to < from {
        return Err(AppError::BadRequest("`to` is before `from`".into()));
    }
    Ok(birthdays::list(&store::list(db, user)?, from, to))
}

/// Today's birthdays not announced yet this year (when reminders are on);
/// each is claimed, so it is announced once.
pub fn due_birthdays(db: &Db, user: &str, today: NaiveDate) -> Result<Vec<Json>, AppError> {
    if !store::settings(db, user)?.birthday_reminders {
        return Ok(Vec::new());
    }
    let year = today.format("%Y").to_string();
    let mut out = Vec::new();
    for row in birthdays::list(&store::list(db, user)?, today, today) {
        let id = row["contact_id"].as_str().unwrap_or_default().to_string();
        if store::claim_birthday(db, user, &id, &year)? {
            out.push(row);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_update_merge_import_export() {
        let db = store::testdb::open("ops");
        let a = create(&db, "u", &json!({ "name": "Marco Rossi", "email": "marco@x.it", "birthday": "1990-06-01" })).unwrap();
        assert!(create(&db, "u", &json!({ "notes": "nobody" })).is_err());
        let b = create(&db, "u", &json!({ "given_name": "Marco", "family_name": "Rossi", "phones": ["333 1"] })).unwrap();
        let up = update(&db, "u", &a.id, &json!({ "add_emails": ["m@work.it"], "favorite": true, "add_groups": "Work" })).unwrap();
        assert_eq!(up.emails.len(), 2);
        assert!(up.favorite);
        assert_eq!(up.groups, vec!["Work"]);
        assert!(update(&db, "u", &a.id, &json!({ "account_id": "nope" })).is_err());

        let m = merge(&db, "u", &[a.id.clone(), b.id.clone()]).unwrap();
        assert_eq!(m.phones.len(), 1);
        assert!(store::get(&db, "u", &b.id).unwrap().is_none());

        let text = export(&db, "u", &select(&db, "u", &[], None).unwrap(), vcard::Version::V4).unwrap();
        assert!(text.contains("VERSION:4.0"));
        // Re-importing the same card is a no-op; a new UID creates a contact.
        let rep = import(&db, "u", &text, None).unwrap();
        assert_eq!((rep.created, rep.updated, rep.skipped), (0, 0, 1));
        let rep = import(&db, "u", "BEGIN:VCARD\nVERSION:3.0\nFN:Anna Verdi\nUID:x2\nEND:VCARD", None).unwrap();
        assert_eq!(rep.created, 1);
        assert!(import(&db, "u", "nothing", None).is_err());
        assert_eq!(select(&db, "u", &[], Some("work")).unwrap().len(), 1);
    }

    #[test]
    fn due_birthdays_once() {
        let db = store::testdb::open("due");
        create(&db, "u", &json!({ "name": "Anna", "birthday": "--12-05" })).unwrap();
        let today = NaiveDate::from_ymd_opt(2026, 12, 5).unwrap();
        assert_eq!(due_birthdays(&db, "u", today).unwrap().len(), 1);
        assert_eq!(due_birthdays(&db, "u", today).unwrap().len(), 0);
        let next = NaiveDate::from_ymd_opt(2027, 12, 5).unwrap();
        assert_eq!(due_birthdays(&db, "u", next).unwrap().len(), 1);
        store::save_settings(&db, "u", &store::Settings { birthday_reminders: false, sort_order: "family".into() }).unwrap();
        let later = NaiveDate::from_ymd_opt(2028, 12, 5).unwrap();
        assert!(due_birthdays(&db, "u", later).unwrap().is_empty());
    }
}
