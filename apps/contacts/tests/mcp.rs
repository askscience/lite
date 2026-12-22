//! `lite-contacts --mcp` through its real stdio server, in a private home:
//! every tool, the database the window reads, the refresh messages.

use lite_compat::Db;
use lite_contacts_core::{store, MIGRATIONS};
use lite_mcp::testing::{Sandbox, TIMEOUT};
use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_lite-contacts");
const USER: &str = "local";

/// The window's view of the book: the same file, the same core.
fn book(sb: &Sandbox) -> Db {
    let db = Db::open_file(&sb.data_dir("contacts").join("contacts.db")).unwrap();
    db.migrate(MIGRATIONS).unwrap();
    db
}

#[test]
fn tools_are_listed_with_schemas() {
    let sb = Sandbox::new("contacts-list");
    let mut c = sb.start(BIN);
    assert_eq!(c.server_info()["name"], "lite-contacts");
    assert!(c.instructions().contains("contacts_search"));
    assert!(c.instructions().split_whitespace().count() < 130);
    let tools = c.list_tools(TIMEOUT).unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "contacts_search", "contacts_get", "contacts_create", "contacts_update", "contacts_delete", "contacts_import", "contacts_export",
            "contacts_birthdays", "contacts_pins", "contacts_groups", "contacts_duplicates", "contacts_merge", "contacts_sync", "contacts_settings",
        ]
    );
    let t = |n: &str| tools.iter().find(|t| t.name == n).unwrap();
    for n in ["contacts_search", "contacts_get", "contacts_birthdays", "contacts_duplicates"] {
        assert!(t(n).read_only(), "{n}");
    }
    for n in ["contacts_delete", "contacts_merge", "contacts_groups"] {
        assert!(t(n).destructive(), "{n}");
    }
    for n in ["contacts_create", "contacts_update", "contacts_import", "contacts_export", "contacts_sync", "contacts_settings"] {
        assert!(!t(n).destructive() && !t(n).read_only(), "{n}");
    }
    assert!(t("contacts_sync").open_world());
    assert!(!t("contacts_create").open_world());
    assert_eq!(t("contacts_update").input_schema["required"], json!(["contact_id"]));
    assert_eq!(t("contacts_settings").input_schema["properties"]["sort_order"]["enum"], json!(["family", "given"]));
    for tool in &tools {
        assert_eq!(tool.input_schema["type"], "object", "{}", tool.name);
        assert!(!tool.description.is_empty() && tool.title.is_some(), "{}", tool.name);
    }
}

#[test]
fn create_search_get_update_delete() {
    let sb = Sandbox::new("contacts-crud");
    let window = sb.listen("lite-contacts");
    let widgets = sb.listen("lite-contacts-widgets");
    let mut c = sb.start(BIN);

    let marco = sb.ok(&mut c, "contacts_create", json!({
        "given_name": "Marco", "family_name": "Rossi", "company": "Acme",
        "emails": [{"label": "work", "value": "marco@acme.example"}], "phones": ["+39 333 1234567"], "groups": ["Work"]
    }));
    let id = marco["contact_id"].as_str().unwrap().to_string();
    assert_eq!(marco["display_name"], "Marco Rossi");
    assert_eq!(window.messages(), ["refresh"]);
    assert_eq!(widgets.messages(), ["refresh"]);
    sb.ok(&mut c, "add_contact", json!({"name": "Anna Bianchi", "birthday": "--03-15"}));
    assert!(sb.err(&mut c, "contacts_create", json!({"notes": "nobody"})).contains("needs a name"));

    // The window reads what the tool wrote.
    let db = book(&sb);
    let stored = store::require(&db, USER, &id).unwrap();
    assert_eq!((stored.given_name.as_str(), stored.family_name.as_str(), stored.company.as_str()), ("Marco", "Rossi", "Acme"));
    assert_eq!(stored.emails[0].value, "marco@acme.example");
    assert_eq!(store::list(&db, USER).unwrap().len(), 2);

    let r = sb.ok(&mut c, "contacts_search", json!({"query": "rossi"}));
    assert_eq!((r["count"].as_u64(), r["total"].as_u64()), (Some(1), Some(1)));
    assert_eq!(r["contacts"][0], json!({
        "contact_id": id, "name": "Marco Rossi", "emails": stored.emails, "phones": stored.phones, "company": "Acme", "groups": ["Work"]
    }));
    assert_eq!(sb.ok(&mut c, "contacts_search", json!({"group": "work"}))["count"], 1);
    assert_eq!(sb.ok(&mut c, "contacts_search", json!({"favorites": true}))["count"], 0);
    assert_eq!(sb.ok(&mut c, "contacts_search", json!({"limit": 1}))["total"], 2);
    assert!(sb.err(&mut c, "contacts_search", json!({"limit": "x"})).contains("limit"));

    // By id or by name; the open window is asked to show it.
    window.messages();
    let got = sb.ok(&mut c, "contacts_get", json!({"contact_id": "Marco Rossi"}));
    assert_eq!(got["contact_id"], id);
    assert!(got.get("uid").is_none() && got.get("photo_url").is_none());
    assert_eq!(window.messages(), [format!("open {id}")]);
    assert!(sb.err(&mut c, "contacts_get", json!({"contact_id": "Nobody Here"})).len() > 3);

    // Only what is given changes; add_* append; a photo from the home.
    let img = sb.home().join("me.png");
    image::RgbImage::from_pixel(8, 8, image::Rgb([200, 30, 30])).save(&img).unwrap();
    let up = sb.ok(&mut c, "contacts_update", json!({
        "contact_id": id, "title": "CTO", "favorite": true, "add_emails": ["marco@home.example"], "photo_path": "me.png"
    }));
    assert_eq!(up["title"], "CTO");
    assert_eq!(up["favorite"], true);
    assert_eq!(up["emails"].as_array().unwrap().len(), 2);
    assert!(store::get_photo(&db, USER, &id).unwrap().is_some());
    assert_eq!(store::require(&db, USER, &id).unwrap().company, "Acme");
    sb.ok(&mut c, "contacts_update", json!({"contact_id": id, "remove_photo": true}));
    assert!(store::get_photo(&db, USER, &id).unwrap().is_none());
    assert!(sb.err(&mut c, "contacts_update", json!({"contact_id": id, "photo_path": "../etc/passwd"})).contains("inside the home"));
    assert!(sb.err(&mut c, "contacts_update", json!({"title": "x"})).contains("contact_id required"));

    // Settings.
    let s = sb.ok(&mut c, "contacts_settings", json!({}));
    let s2 = sb.ok(&mut c, "contacts_settings", json!({"sort_order": "given", "birthday_reminders": false}));
    assert_eq!(s2["sort_order"], "given");
    assert_eq!(s2["birthday_reminders"], false);
    assert_ne!(s, s2);
    assert_eq!(store::settings(&db, USER).unwrap().sort_order, "given");
    assert!(sb.err(&mut c, "contacts_settings", json!({"sort_order": "age"})).contains("sort_order"));

    // Delete needs confirm: true.
    window.messages();
    assert!(sb.err(&mut c, "contacts_delete", json!({"contact_id": id, "confirm": false})).contains("confirm"));
    assert!(sb.err(&mut c, "contacts_delete", json!({"contact_id": id})).contains("confirm"));
    assert!(store::get(&db, USER, &id).unwrap().is_some());
    let d = sb.ok(&mut c, "contacts_delete", json!({"contact_id": id, "confirm": true}));
    assert_eq!(d, json!({"deleted": 1, "names": ["Marco Rossi"]}));
    assert!(store::get(&db, USER, &id).unwrap().is_none());
    assert_eq!(window.messages(), ["refresh"]);
}

#[test]
fn groups_birthdays_duplicates_merge() {
    let sb = Sandbox::new("contacts-groups");
    let mut c = sb.start(BIN);
    let a = sb.ok(&mut c, "contacts_create", json!({"name": "Luca Verdi", "emails": ["luca@x.example"], "birthday": "1990-03-15"}))["contact_id"].as_str().unwrap().to_string();
    let b = sb.ok(&mut c, "contacts_create", json!({"name": "L. Verdi", "emails": ["luca@x.example"], "phones": ["+39 06 1234567"], "groups": ["Friends"]}))["contact_id"].as_str().unwrap().to_string();

    let g = sb.ok(&mut c, "contacts_groups", json!({}));
    assert_eq!(g, json!({"action": "list", "changed": 0, "groups": [{"name": "Friends", "count": 1}]}));
    let g = sb.ok(&mut c, "contacts_groups", json!({"action": "add", "group": "Friends", "contact_ids": [a]}));
    assert_eq!((g["changed"].as_u64(), g["groups"][0]["count"].as_u64()), (Some(1), Some(2)));
    let g = sb.ok(&mut c, "contacts_groups", json!({"action": "rename", "group": "Friends", "to": "Mates"}));
    assert_eq!(g["groups"][0]["name"], "Mates");
    assert!(sb.err(&mut c, "contacts_groups", json!({"action": "rename", "group": "Mates"})).contains("to required"));
    assert!(sb.err(&mut c, "contacts_groups", json!({"action": "add", "group": "Mates"})).contains("contact_ids required"));
    assert!(sb.err(&mut c, "contacts_groups", json!({"action": "shuffle"})).contains("action"));

    let bd = sb.ok(&mut c, "contacts_birthdays", json!({"from": "2027-03-01", "to": "2027-03-31"}));
    assert_eq!(bd["from"], "2027-03-01");
    assert_eq!(bd["count"], 1);
    assert_eq!(bd["birthdays"][0]["date"], "2027-03-15");
    assert_eq!(bd["birthdays"][0]["age"], 37);
    assert!(bd["birthdays"][0].get("photo_url").is_none());
    assert_eq!(sb.ok(&mut c, "contacts_birthdays", json!({"from": "2027-03-16", "days": 10}))["count"], 0);
    assert!(sb.err(&mut c, "contacts_birthdays", json!({"from": "someday"})).len() > 3);

    let dup = sb.ok(&mut c, "contacts_duplicates", json!({}));
    assert_eq!(dup["count"], 1);
    assert_eq!(dup["groups"][0]["contacts"].as_array().unwrap().len(), 2);

    let m = sb.ok(&mut c, "contacts_merge", json!({"contact_ids": [a, b]}));
    assert_eq!(m["contact_id"], a);
    assert_eq!(m["phones"].as_array().unwrap().len(), 1, "the other's phone came along");
    let db = book(&sb);
    assert!(store::get(&db, USER, &b).unwrap().is_none());
    assert_eq!(store::list(&db, USER).unwrap().len(), 1);

    let g = sb.ok(&mut c, "contacts_groups", json!({"action": "delete", "group": "Mates"}));
    assert_eq!(g["groups"], json!([]));
    assert!(store::require(&db, USER, &a).unwrap().groups.is_empty());
}

#[test]
fn import_export_and_sync() {
    let sb = Sandbox::new("contacts-vcf");
    let window = sb.listen("lite-contacts");
    let mut c = sb.start(BIN);
    let vcf = "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:u-1\r\nFN:Sara Neri\r\nN:Neri;Sara;;;\r\nEMAIL;TYPE=work:sara@n.example\r\nEND:VCARD\r\n";
    let r = sb.ok(&mut c, "contacts_import", json!({"vcf": vcf}));
    assert_eq!((r["created"].as_u64(), r["updated"].as_u64(), r["count"].as_u64()), (Some(1), Some(0), Some(1)));
    assert_eq!(window.messages(), ["refresh"]);
    // The same UID from a file in the home updates it.
    std::fs::create_dir_all(sb.home().join("Downloads")).unwrap();
    std::fs::write(sb.home().join("Downloads/c.vcf"), vcf.replace("sara@n.example", "sara@new.example")).unwrap();
    let r = sb.ok(&mut c, "contacts_import", json!({"path": "Downloads/c.vcf"}));
    assert_eq!((r["created"].as_u64(), r["updated"].as_u64()), (Some(0), Some(1)));
    let db = book(&sb);
    let all = store::list(&db, USER).unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].emails[0].value, "sara@new.example");
    assert!(sb.err(&mut c, "contacts_import", json!({})).contains("path or vcf required"));
    assert!(sb.err(&mut c, "contacts_import", json!({"path": "missing.vcf"})).contains("not found"));

    let e = sb.ok(&mut c, "contacts_export", json!({"version": "4.0"}));
    assert_eq!((e["count"].as_u64(), e["version"].as_str()), (Some(1), Some("4.0")));
    let path = e["path"].as_str().unwrap();
    assert!(path.starts_with("Documents/") && path.ends_with(".vcf"), "{path}");
    let text = std::fs::read_to_string(sb.home().join(path)).unwrap();
    assert!(text.contains("VERSION:4.0") && text.contains("sara@new.example"));
    // Never overwrites: a second export gets another name.
    let e2 = sb.ok(&mut c, "contacts_export", json!({"query": "sara", "path": "Documents"}));
    assert_ne!(e2["path"], e["path"]);
    assert!(sb.err(&mut c, "contacts_export", json!({"query": "nobody"})).contains("no contacts"));
    assert!(sb.err(&mut c, "contacts_export", json!({"version": "2.1"})).contains("version"));

    // No accounts: nothing to sync and no network.
    assert_eq!(sb.ok(&mut c, "contacts_sync", json!({})), json!({"accounts": [], "count": 0}));
    assert!(sb.err(&mut c, "contacts_sync", json!({"account": "nope"})).len() > 3);
}

#[test]
fn starts_without_touching_the_database() {
    let sb = Sandbox::new("contacts-lazy");
    let mut c = sb.start(BIN);
    c.list_tools(TIMEOUT).unwrap();
    assert!(!sb.data_dir("contacts").join("contacts.db").exists(), "the database opens on the first call");
    let _: Value = sb.ok(&mut c, "contacts_search", json!({}));
    assert!(sb.data_dir("contacts").join("contacts.db").exists());
}
