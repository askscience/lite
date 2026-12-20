//! The contact model, its JSON shape and the derived fields (display name,
//! sort keys, search haystack).

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::text::{clean, fold, index_letter, phone_digits};

/// One labelled value (an email, a phone number, a website).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Labeled {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub value: String,
}

/// A postal address.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Address {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub street: String,
    #[serde(default)]
    pub city: String,
    #[serde(default)]
    pub region: String,
    #[serde(default)]
    pub postal_code: String,
    #[serde(default)]
    pub country: String,
}

impl Address {
    pub fn is_empty(&self) -> bool {
        self.street.is_empty() && self.city.is_empty() && self.region.is_empty()
            && self.postal_code.is_empty() && self.country.is_empty()
    }

    /// One line: "Via Roma 1, 00100 Roma, Italy".
    pub fn one_line(&self) -> String {
        let city = [self.postal_code.as_str(), self.city.as_str()]
            .iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" ");
        [self.street.as_str(), city.as_str(), self.region.as_str(), self.country.as_str()]
            .iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(", ")
    }
}

/// A contact as stored (minus the photo bytes).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Contact {
    pub id: String,
    pub uid: String,
    pub prefix: String,
    pub given_name: String,
    pub middle_name: String,
    pub family_name: String,
    pub suffix: String,
    pub nickname: String,
    pub company: String,
    pub department: String,
    pub title: String,
    pub birthday: String,
    pub notes: String,
    pub favorite: bool,
    pub emails: Vec<Labeled>,
    pub phones: Vec<Labeled>,
    pub addresses: Vec<Address>,
    pub urls: Vec<Labeled>,
    pub groups: Vec<String>,
    pub photo_rev: i64,
    pub has_photo: bool,
    pub account_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

pub const MAX_NAME: usize = 200;
pub const MAX_NOTES: usize = 10_000;
pub const MAX_ITEMS: usize = 50;

/// Normalize a label: trimmed, lowercase for the standard ones so "Work",
/// "WORK" and "work" are one label; custom labels keep their spelling.
pub fn norm_label(s: &str) -> String {
    let t = clean(s, 60);
    let lower = t.to_lowercase();
    match lower.as_str() {
        "home" | "work" | "mobile" | "cell" | "other" | "main" | "fax" | "pager" | "school" | "personal" => {
            if lower == "cell" { "mobile".into() } else { lower }
        }
        _ => t,
    }
}

fn clean_labeled(items: Vec<Labeled>, max: usize) -> Vec<Labeled> {
    let mut out: Vec<Labeled> = Vec::new();
    for it in items {
        let value = clean(&it.value, max);
        if value.is_empty() || out.iter().any(|o| o.value.eq_ignore_ascii_case(&value)) {
            continue;
        }
        out.push(Labeled { label: norm_label(&it.label), value });
        if out.len() >= MAX_ITEMS { break; }
    }
    out
}

fn clean_addresses(items: Vec<Address>) -> Vec<Address> {
    items.into_iter()
        .map(|a| Address {
            label: norm_label(&a.label),
            street: clean(&a.street, 500),
            city: clean(&a.city, 200),
            region: clean(&a.region, 200),
            postal_code: clean(&a.postal_code, 40),
            country: clean(&a.country, 200),
        })
        .filter(|a| !a.is_empty())
        .take(MAX_ITEMS)
        .collect()
}

pub fn clean_groups(items: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for g in items {
        let g = clean(&g, 80);
        if g.is_empty() || out.iter().any(|o| fold(o) == fold(&g)) { continue; }
        out.push(g);
        if out.len() >= MAX_ITEMS { break; }
    }
    out
}

/// Normalize a birthday to "YYYY-MM-DD" or "--MM-DD". Accepts those forms,
/// "YYYYMMDD", "--MMDD", "MM-DD", an ISO date-time, and "DD/MM/YYYY".
/// Empty stays empty; anything else is an error.
pub fn normalize_birthday(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Ok(String::new());
    }
    let s = s.split(['T', ' ']).next().unwrap_or(s);
    let bad = || format!("invalid birthday \"{raw}\" (use YYYY-MM-DD or --MM-DD)");
    let check = |y: Option<i32>, m: u32, d: u32| -> Result<String, String> {
        let year = y.unwrap_or(2000); // a leap year, so --02-29 is valid
        if chrono::NaiveDate::from_ymd_opt(year, m, d).is_none() {
            return Err(bad());
        }
        Ok(match y {
            Some(y) => format!("{y:04}-{m:02}-{d:02}"),
            None => format!("--{m:02}-{d:02}"),
        })
    };
    let num = |t: &str| t.parse::<u32>().map_err(|_| bad());
    if let Some(rest) = s.strip_prefix("--") {
        let digits: String = rest.chars().filter(|c| c.is_ascii_digit()).collect();
        if digits.len() != 4 { return Err(bad()); }
        return check(None, num(&digits[..2])?, num(&digits[2..])?);
    }
    if s.contains('/') {
        let p: Vec<&str> = s.split('/').collect();
        if p.len() == 3 {
            return check(Some(num(p[2])? as i32), num(p[1])?, num(p[0])?);
        }
        return Err(bad());
    }
    let p: Vec<&str> = s.split('-').collect();
    match p.len() {
        3 if p[0].len() == 4 => check(Some(num(p[0])? as i32), num(p[1])?, num(p[2])?),
        2 => check(None, num(p[0])?, num(p[1])?),
        1 if s.len() == 8 && s.chars().all(|c| c.is_ascii_digit()) => {
            check(Some(num(&s[..4])? as i32), num(&s[4..6])?, num(&s[6..])?)
        }
        _ => Err(bad()),
    }
}

/// Fields a create or update may carry; `None` leaves a field unchanged.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ContactInput {
    pub prefix: Option<String>,
    pub given_name: Option<String>,
    pub middle_name: Option<String>,
    pub family_name: Option<String>,
    pub suffix: Option<String>,
    pub nickname: Option<String>,
    pub company: Option<String>,
    pub department: Option<String>,
    pub title: Option<String>,
    pub birthday: Option<String>,
    pub notes: Option<String>,
    pub favorite: Option<bool>,
    pub emails: Option<Vec<Labeled>>,
    pub phones: Option<Vec<Labeled>>,
    pub addresses: Option<Vec<Address>>,
    pub urls: Option<Vec<Labeled>>,
    pub groups: Option<Vec<String>>,
    pub account_id: Option<String>,
    /// A single display name ("Mario Rossi") split into given/family when
    /// no name parts are given.
    pub name: Option<String>,
}

impl ContactInput {
    /// Parse a loose JSON object (window or tool params). Accepts plain
    /// strings in the lists (`"emails": ["a@b.c"]`) as well as objects.
    pub fn from_json(v: &Value) -> Result<Self, String> {
        let mut v = v.clone();
        if let Some(obj) = v.as_object_mut() {
            for key in ["emails", "phones", "urls"] {
                if let Some(Value::String(s)) = obj.get(key) {
                    let list: Vec<Value> = s.split([',', ';']).map(|x| json!({ "value": x.trim() })).collect();
                    obj.insert(key.into(), Value::Array(list));
                } else if let Some(Value::Array(items)) = obj.get_mut(key) {
                    for it in items.iter_mut() {
                        if let Value::String(s) = it { *it = json!({ "value": s }); }
                    }
                }
            }
            if let Some(Value::String(s)) = obj.get("groups") {
                let list: Vec<Value> = s.split(',').map(|x| Value::String(x.trim().into())).collect();
                obj.insert("groups".into(), Value::Array(list));
            }
            // Single-value aliases the model may send.
            for (alias, key) in [("email", "emails"), ("phone", "phones"), ("url", "urls")] {
                if let Some(Value::String(s)) = obj.get(alias).cloned() {
                    if !obj.contains_key(key) {
                        obj.insert(key.into(), json!([{ "value": s }]));
                    }
                }
            }
            for (alias, key) in [("first_name", "given_name"), ("last_name", "family_name"),
                ("surname", "family_name"), ("organization", "company"), ("job_title", "title"),
                ("note", "notes"), ("display_name", "name"), ("full_name", "name")] {
                if let Some(val) = obj.get(alias).cloned() {
                    if !obj.contains_key(key) { obj.insert(key.into(), val); }
                }
            }
        }
        serde_json::from_value(v).map_err(|e| format!("invalid contact: {e}"))
    }
}

/// Split "Mario De Rossi" into ("Mario", "De Rossi"): the first word is the
/// given name, the rest the family name.
pub fn split_name(full: &str) -> (String, String) {
    let full = full.trim();
    match full.split_once(char::is_whitespace) {
        Some((g, f)) => (g.trim().to_string(), f.trim().to_string()),
        None => (full.to_string(), String::new()),
    }
}

impl Contact {
    /// Apply an input over this contact (create = apply over default).
    pub fn apply(&mut self, input: ContactInput) -> Result<(), String> {
        let set = |slot: &mut String, v: Option<String>, max: usize| {
            if let Some(v) = v { *slot = clean(&v, max); }
        };
        set(&mut self.prefix, input.prefix, 40);
        set(&mut self.given_name, input.given_name, MAX_NAME);
        set(&mut self.middle_name, input.middle_name, MAX_NAME);
        set(&mut self.family_name, input.family_name, MAX_NAME);
        set(&mut self.suffix, input.suffix, 40);
        set(&mut self.nickname, input.nickname, MAX_NAME);
        set(&mut self.company, input.company, MAX_NAME);
        set(&mut self.department, input.department, MAX_NAME);
        set(&mut self.title, input.title, MAX_NAME);
        if let Some(name) = input.name {
            if self.given_name.is_empty() && self.family_name.is_empty() {
                let (g, f) = split_name(&clean(&name, MAX_NAME * 2));
                self.given_name = clean(&g, MAX_NAME);
                self.family_name = clean(&f, MAX_NAME);
            }
        }
        if let Some(b) = input.birthday { self.birthday = normalize_birthday(&b)?; }
        if let Some(n) = input.notes { self.notes = n.trim().chars().take(MAX_NOTES).collect(); }
        if let Some(f) = input.favorite { self.favorite = f; }
        if let Some(e) = input.emails { self.emails = clean_labeled(e, 320); }
        if let Some(p) = input.phones { self.phones = clean_labeled(p, 60); }
        if let Some(a) = input.addresses { self.addresses = clean_addresses(a); }
        if let Some(u) = input.urls { self.urls = clean_labeled(u, 1000); }
        if let Some(g) = input.groups { self.groups = clean_groups(g); }
        if let Some(a) = input.account_id {
            self.account_id = Some(a).filter(|s| !s.trim().is_empty());
        }
        Ok(())
    }

    /// Whether the contact has anything that names it.
    pub fn is_blank(&self) -> bool {
        self.given_name.is_empty() && self.family_name.is_empty() && self.middle_name.is_empty()
            && self.nickname.is_empty() && self.company.is_empty() && self.emails.is_empty()
            && self.phones.is_empty()
    }

    /// The structured full name: "Dr. Mario Luigi Rossi Jr.".
    pub fn full_name(&self) -> String {
        [&self.prefix, &self.given_name, &self.middle_name, &self.family_name, &self.suffix]
            .iter().filter(|s| !s.is_empty()).map(|s| s.as_str()).collect::<Vec<_>>().join(" ")
    }

    /// What the contact is called in lists: the name, else the nickname,
    /// the company, the first email or phone.
    pub fn display_name(&self) -> String {
        let n = [&self.given_name, &self.middle_name, &self.family_name]
            .iter().filter(|s| !s.is_empty()).map(|s| s.as_str()).collect::<Vec<_>>().join(" ");
        if !n.is_empty() { return n; }
        if !self.nickname.is_empty() { return self.nickname.clone(); }
        if !self.company.is_empty() { return self.company.clone(); }
        if let Some(e) = self.emails.first() { return e.value.clone(); }
        if let Some(p) = self.phones.first() { return p.value.clone(); }
        String::new()
    }

    /// Folded sort keys: (by family name, by given name).
    pub fn sort_keys(&self) -> (String, String) {
        let display = fold(&self.display_name());
        let fam = if self.family_name.is_empty() {
            display.clone()
        } else {
            fold(&format!("{} {} {}", self.family_name, self.given_name, self.middle_name)).trim().to_string()
        };
        let giv = if self.given_name.is_empty() {
            display
        } else {
            fold(&format!("{} {} {}", self.given_name, self.middle_name, self.family_name)).trim().to_string()
        };
        (fam, giv)
    }

    /// The folded haystack the search matches: names, nickname, company,
    /// title, emails, phones (as written and as digits), cities, groups.
    pub fn search_text(&self) -> String {
        let mut parts: Vec<String> = vec![
            self.full_name(), self.nickname.clone(), self.company.clone(),
            self.department.clone(), self.title.clone(),
        ];
        for e in &self.emails { parts.push(e.value.clone()); }
        for p in &self.phones { parts.push(p.value.clone()); parts.push(phone_digits(&p.value)); }
        for a in &self.addresses { parts.push(a.city.clone()); parts.push(a.country.clone()); }
        for g in &self.groups { parts.push(g.clone()); }
        fold(&parts.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" "))
    }

    pub fn photo_url(&self) -> Option<String> {
        self.has_photo.then(|| format!("/api/contacts/{}/photo?v={}", self.id, self.photo_rev))
    }

    /// Full JSON (the detail view and `contacts_get`).
    pub fn to_json(&self) -> Value {
        json!({
            "contact_id": self.id,
            "uid": self.uid,
            "display_name": self.display_name(),
            "full_name": self.full_name(),
            "prefix": self.prefix,
            "given_name": self.given_name,
            "middle_name": self.middle_name,
            "family_name": self.family_name,
            "suffix": self.suffix,
            "nickname": self.nickname,
            "company": self.company,
            "department": self.department,
            "title": self.title,
            "birthday": self.birthday,
            "notes": self.notes,
            "favorite": self.favorite,
            "emails": self.emails,
            "phones": self.phones,
            "addresses": self.addresses,
            "urls": self.urls,
            "groups": self.groups,
            "has_photo": self.has_photo,
            "photo_url": self.photo_url(),
            "account_id": self.account_id,
            "created_at": self.created_at,
            "updated_at": self.updated_at,
        })
    }

    /// Light JSON for the list: what a row and the client-side search need.
    pub fn to_summary(&self, sort_order: &str) -> Value {
        let (fam, giv) = self.sort_keys();
        let key = if sort_order == "given" { giv } else { fam };
        json!({
            "contact_id": self.id,
            "display_name": self.display_name(),
            "given_name": self.given_name,
            "family_name": self.family_name,
            "company": self.company,
            "title": self.title,
            "email": self.emails.first().map(|e| e.value.clone()).unwrap_or_default(),
            "phone": self.phones.first().map(|p| p.value.clone()).unwrap_or_default(),
            "favorite": self.favorite,
            "groups": self.groups,
            "photo_url": self.photo_url(),
            "birthday": self.birthday,
            "account_id": self.account_id,
            "letter": index_letter(&key),
            "sort": key,
            "search": self.search_text(),
        })
    }

    /// Compact JSON for the model (no internal fields, empty ones dropped).
    pub fn to_tool_json(&self) -> Value {
        let mut v = self.to_json();
        if let Some(obj) = v.as_object_mut() {
            obj.remove("uid");
            obj.remove("photo_url");
            obj.remove("created_at");
            obj.retain(|_, val| match val {
                Value::String(s) => !s.is_empty(),
                Value::Array(a) => !a.is_empty(),
                Value::Null => false,
                _ => true,
            });
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn birthdays_normalize() {
        assert_eq!(normalize_birthday("1985-03-07").unwrap(), "1985-03-07");
        assert_eq!(normalize_birthday("19850307").unwrap(), "1985-03-07");
        assert_eq!(normalize_birthday("--0307").unwrap(), "--03-07");
        assert_eq!(normalize_birthday("--03-07").unwrap(), "--03-07");
        assert_eq!(normalize_birthday("03-07").unwrap(), "--03-07");
        assert_eq!(normalize_birthday("07/03/1985").unwrap(), "1985-03-07");
        assert_eq!(normalize_birthday("1985-03-07T00:00:00Z").unwrap(), "1985-03-07");
        assert_eq!(normalize_birthday("--02-29").unwrap(), "--02-29");
        assert!(normalize_birthday("1985-02-30").is_err());
        assert!(normalize_birthday("tomorrow").is_err());
        assert_eq!(normalize_birthday("").unwrap(), "");
    }

    #[test]
    fn input_accepts_loose_shapes() {
        let input = ContactInput::from_json(&json!({
            "name": "Mario De Rossi", "email": "mario@example.com",
            "phones": ["+39 333 1234567"], "groups": "Family, Work", "organization": "ACME",
        })).unwrap();
        let mut c = Contact::default();
        c.apply(input).unwrap();
        assert_eq!(c.given_name, "Mario");
        assert_eq!(c.family_name, "De Rossi");
        assert_eq!(c.emails[0].value, "mario@example.com");
        assert_eq!(c.phones[0].value, "+39 333 1234567");
        assert_eq!(c.groups, vec!["Family", "Work"]);
        assert_eq!(c.company, "ACME");
        assert_eq!(c.display_name(), "Mario De Rossi");
    }

    #[test]
    fn display_name_falls_back() {
        let mut c = Contact { company: "ACME".into(), ..Default::default() };
        assert_eq!(c.display_name(), "ACME");
        c.nickname = "Bob".into();
        assert_eq!(c.display_name(), "Bob");
        let (fam, _) = c.sort_keys();
        assert_eq!(fam, "bob");
    }

    #[test]
    fn labels_dedupe_and_normalize() {
        let mut c = Contact::default();
        c.apply(ContactInput {
            emails: Some(vec![
                Labeled { label: "WORK".into(), value: "a@b.c".into() },
                Labeled { label: "home".into(), value: "A@B.C".into() },
                Labeled { label: "cell".into(), value: " ".into() },
            ]),
            phones: Some(vec![Labeled { label: "Cell".into(), value: "123".into() }]),
            ..Default::default()
        }).unwrap();
        assert_eq!(c.emails.len(), 1);
        assert_eq!(c.emails[0].label, "work");
        assert_eq!(c.phones[0].label, "mobile");
    }
}
