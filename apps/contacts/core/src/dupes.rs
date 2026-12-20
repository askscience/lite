//! Duplicate suggestions and merging.

use std::collections::HashMap;

use serde_json::{json, Value};

use crate::model::{clean_groups, Contact};
use crate::text::{fold, phone_key};

/// Groups of contacts that look like the same person: the same email, the
/// same phone number (last nine digits) or the same full name. Each group
/// is listed once, with the reason.
pub fn suggestions(contacts: &[Contact]) -> Vec<Value> {
    // Union-find over contact indexes.
    let mut parent: Vec<usize> = (0..contacts.len()).collect();
    fn find(p: &mut [usize], i: usize) -> usize {
        let mut r = i;
        while p[r] != r { r = p[r]; }
        let mut j = i;
        while p[j] != r { let n = p[j]; p[j] = r; j = n; }
        r
    }
    let mut reasons: HashMap<usize, &'static str> = HashMap::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for (i, c) in contacts.iter().enumerate() {
        let mut keys: Vec<(String, &'static str)> = Vec::new();
        for e in &c.emails { keys.push((format!("e:{}", e.value.trim().to_lowercase()), "email")); }
        for p in &c.phones {
            let k = phone_key(&p.value);
            if k.len() >= 6 { keys.push((format!("p:{k}"), "phone")); }
        }
        let name = fold(&[&c.given_name, &c.middle_name, &c.family_name].iter().filter(|s| !s.is_empty()).map(|s| s.as_str()).collect::<Vec<_>>().join(" "));
        if name.contains(' ') { keys.push((format!("n:{name}"), "name")); }
        for (k, why) in keys {
            match seen.get(&k) {
                Some(&j) => {
                    let (a, b) = (find(&mut parent, i), find(&mut parent, j));
                    if a != b {
                        parent[a] = b;
                        reasons.entry(b).or_insert(why);
                        if let Some(r) = reasons.remove(&a) { reasons.entry(b).or_insert(r); }
                    }
                }
                None => { seen.insert(k, i); }
            }
        }
    }
    let mut groups: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..contacts.len() {
        let r = find(&mut parent, i);
        groups.entry(r).or_default().push(i);
    }
    let mut out: Vec<(String, Value)> = groups.into_iter()
        .filter(|(_, v)| v.len() > 1)
        .map(|(root, members)| {
            let first = contacts[members[0]].display_name();
            (fold(&first), json!({
                "reason": reasons.get(&root).copied().unwrap_or("name"),
                "contacts": members.iter().map(|&i| {
                    let c = &contacts[i];
                    json!({
                        "contact_id": c.id,
                        "display_name": c.display_name(),
                        "email": c.emails.first().map(|e| e.value.clone()).unwrap_or_default(),
                        "phone": c.phones.first().map(|p| p.value.clone()).unwrap_or_default(),
                        "photo_url": c.photo_url(),
                    })
                }).collect::<Vec<_>>(),
            }))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out.into_iter().map(|(_, v)| v).collect()
}

/// Merge `others` into `primary`: empty fields are filled from the others,
/// lists are joined without repeats, notes are concatenated, a favourite
/// stays a favourite. The primary keeps its id, UID and account.
pub fn merge(primary: &Contact, others: &[Contact]) -> Contact {
    let mut m = primary.clone();
    for o in others {
        let fill = |slot: &mut String, v: &str| if slot.is_empty() { *slot = v.to_string() };
        fill(&mut m.prefix, &o.prefix);
        fill(&mut m.given_name, &o.given_name);
        fill(&mut m.middle_name, &o.middle_name);
        fill(&mut m.family_name, &o.family_name);
        fill(&mut m.suffix, &o.suffix);
        fill(&mut m.nickname, &o.nickname);
        fill(&mut m.company, &o.company);
        fill(&mut m.department, &o.department);
        fill(&mut m.title, &o.title);
        // A birthday with a year beats one without.
        if m.birthday.is_empty() || (m.birthday.starts_with("--") && !o.birthday.is_empty() && !o.birthday.starts_with("--")) {
            m.birthday = o.birthday.clone();
        }
        if !o.notes.is_empty() && !m.notes.contains(&o.notes) {
            m.notes = if m.notes.is_empty() { o.notes.clone() } else { format!("{}\n\n{}", m.notes, o.notes) };
        }
        m.favorite |= o.favorite;
        for e in &o.emails {
            if !m.emails.iter().any(|x| x.value.eq_ignore_ascii_case(&e.value)) { m.emails.push(e.clone()); }
        }
        for p in &o.phones {
            if !m.phones.iter().any(|x| phone_key(&x.value) == phone_key(&p.value)) { m.phones.push(p.clone()); }
        }
        for a in &o.addresses {
            if !m.addresses.iter().any(|x| fold(&x.one_line()) == fold(&a.one_line())) { m.addresses.push(a.clone()); }
        }
        for u in &o.urls {
            if !m.urls.iter().any(|x| x.value == u.value) { m.urls.push(u.clone()); }
        }
        m.groups.extend(o.groups.iter().cloned());
    }
    m.groups = clean_groups(m.groups);
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Labeled;

    fn c(id: &str, given: &str, family: &str, email: &str, phone: &str) -> Contact {
        Contact {
            id: id.into(), given_name: given.into(), family_name: family.into(),
            emails: if email.is_empty() { vec![] } else { vec![Labeled { label: String::new(), value: email.into() }] },
            phones: if phone.is_empty() { vec![] } else { vec![Labeled { label: String::new(), value: phone.into() }] },
            ..Default::default()
        }
    }

    #[test]
    fn finds_duplicates_by_email_phone_and_name() {
        let list = vec![
            c("1", "Mario", "Rossi", "mario@x.it", ""),
            c("2", "M.", "Rossi", "MARIO@x.it", "+39 333 1234567"),
            c("3", "Mario", "R", "", "3331234567"),
            c("4", "Anna", "Bianchi", "", ""),
            c("5", "Anna", "Bianchi", "", ""),
            c("6", "Solo", "Uno", "", ""),
        ];
        let s = suggestions(&list);
        assert_eq!(s.len(), 2);
        let sizes: Vec<usize> = s.iter().map(|g| g["contacts"].as_array().unwrap().len()).collect();
        assert!(sizes.contains(&3));
        assert!(sizes.contains(&2));
    }

    #[test]
    fn merge_fills_and_joins() {
        let mut a = c("1", "Mario", "", "mario@x.it", "333 1234567");
        a.birthday = "--05-01".into();
        let mut b = c("2", "Mario", "Rossi", "MARIO@x.it", "+39 333 1234567");
        b.birthday = "1980-05-01".into();
        b.emails.push(Labeled { label: "work".into(), value: "m@work.it".into() });
        b.groups = vec!["Work".into()];
        b.favorite = true;
        b.notes = "met at the fair".into();
        let m = merge(&a, &[b]);
        assert_eq!(m.id, "1");
        assert_eq!(m.family_name, "Rossi");
        assert_eq!(m.emails.len(), 2);
        assert_eq!(m.phones.len(), 1);
        assert_eq!(m.birthday, "1980-05-01");
        assert!(m.favorite);
        assert_eq!(m.groups, vec!["Work"]);
        assert_eq!(m.notes, "met at the fair");
    }
}
