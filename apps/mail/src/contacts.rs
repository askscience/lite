//! Recipient suggestions from Lite's address book.
//!
//! LiteAura's compose asked the Contacts plugin's `/api/contacts/search`
//! when it was installed. Here the window reads lite-contacts' database
//! (`~/.local/share/lite/contacts/contacts.db`) through its core's own
//! search, read-only: it is opened only when it exists (never created, no
//! migrations run), and an error leaves it alone for a minute, as LiteAura
//! did. Each contact address becomes a suggestion; the core's
//! `markup::merge_suggestions` puts them before the addresses seen in mail.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use lite_compat::Db;
use lite_contacts_core::store;
use lite_mail_core::markup::Suggestion;

use crate::USER;

pub struct Contacts {
    db: Option<Db>,
    down_until: Option<Instant>,
    path: PathBuf,
}

impl Contacts {
    pub fn new() -> Contacts {
        Contacts { db: None, down_until: None, path: lite_core::paths::data_dir("contacts").join("contacts.db") }
    }

    #[cfg(test)]
    pub fn at(path: PathBuf) -> Contacts {
        Contacts { db: None, down_until: None, path }
    }

    fn db(&mut self) -> Option<&Db> {
        if self.down_until.is_some_and(|t| Instant::now() < t) {
            return None;
        }
        if self.db.is_none() {
            if !self.path.is_file() {
                return None;
            }
            match Db::open(&self.path.to_string_lossy()) {
                Ok(db) => self.db = Some(db),
                Err(_) => {
                    self.down_until = Some(Instant::now() + Duration::from_secs(60));
                    return None;
                }
            }
        }
        self.db.as_ref()
    }

    /// Up to `limit` addresses of contacts matching `query`.
    pub fn search(&mut self, query: &str, limit: usize) -> Vec<Suggestion> {
        let Some(db) = self.db() else { return Vec::new() };
        match store::search(db, USER, query, limit) {
            Ok(list) => {
                let mut out = Vec::new();
                for c in list {
                    let name = c.display_name();
                    for e in c.emails.iter().filter(|e| e.value.contains('@')) {
                        out.push(Suggestion { name: name.clone(), email: e.value.clone(), label: e.label.clone(), favorite: c.favorite, contact: true });
                    }
                    if out.len() >= limit {
                        break;
                    }
                }
                out.truncate(limit);
                out
            }
            Err(_) => {
                // Not a contacts database yet (or locked): try again later.
                self.db = None;
                self.down_until = Some(Instant::now() + Duration::from_secs(60));
                Vec::new()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_address_book_is_never_created() {
        let dir = std::env::temp_dir().join(format!("lite-mail-contacts-{}", std::process::id()));
        let path = dir.join("contacts.db");
        let mut c = Contacts::at(path.clone());
        assert!(c.search("ann", 8).is_empty());
        assert!(!path.exists() && !dir.exists());
    }

    #[test]
    fn contacts_with_addresses_become_suggestions() {
        let dir = std::env::temp_dir().join(format!("lite-mail-contacts-ok-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("contacts.db");
        {
            let db = Db::open_file(&path).unwrap();
            db.migrate(lite_contacts_core::MIGRATIONS).unwrap();
            let mut c = lite_contacts_core::model::Contact {
                given_name: "Ann".into(),
                family_name: "Lee".into(),
                emails: vec![lite_contacts_core::model::Labeled { label: "work".into(), value: "ann@work.example".into() }],
                ..Default::default()
            };
            store::insert(&db, USER, &mut c).unwrap();
        }
        let mut c = Contacts::at(path);
        let found = c.search("ann", 8);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].name.as_str(), found[0].email.as_str(), found[0].contact), ("Ann Lee", "ann@work.example", true));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
