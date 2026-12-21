//! `lite-mail --mcp` through its real stdio server, in a private home, with
//! a local fake IMAP and SMTP server (`lite_mail_core::fakeserver`): no real
//! account is ever reached and nothing leaves the machine.

use lite_compat::Db;
use lite_mail_core::fakeserver::{self, Config, FakeServer};
use lite_mcp::testing::{Sandbox, TIMEOUT};
use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_lite-mail");

#[test]
fn lists_liteauras_tools() {
    let sb = Sandbox::new("mail");
    let mut c = sb.start(BIN);
    assert_eq!(c.server_info()["name"], "lite-mail");
    let tools = c.list_tools(TIMEOUT).unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["mail_archive", "mail_delete", "mail_drafts", "mail_list", "mail_mark", "mail_move", "mail_read", "mail_reply", "mail_save_attachment", "mail_search", "mail_send", "mail_status", "mail_sync", "mail_thread"]);
    let send = tools.iter().find(|t| t.name == "mail_send").unwrap();
    assert!(send.destructive() && send.open_world(), "the chat asks before every send");
    for t in &tools {
        if ["mail_list", "mail_read", "mail_search", "mail_status", "mail_thread"].contains(&t.name.as_str()) {
            assert!(t.read_only(), "{} reads only", t.name);
        }
    }
    let words = c.instructions().split_whitespace().count();
    assert!(words < 120, "instructions are {words} words");
}

/// Stores the fake server's account in the sandbox's mail database (the
/// password encrypted with the sandbox's key file, as the window does).
fn store_account(sb: &Sandbox, srv: &FakeServer) {
    let dir = sb.data_dir("mail");
    std::fs::create_dir_all(&dir).unwrap();
    lite_mail_core::crypto::set_key_file(dir.join("mail.key"));
    let db = Db::open_file(&dir.join("mail.db")).unwrap();
    db.migrate(lite_mail_core::MIGRATIONS).unwrap();
    lite_mail_core::mail::save_account(&db, "local", &srv.account()).unwrap();
}

fn id_of(m: &Value) -> String {
    m["id"].as_str().map(String::from).unwrap_or_else(|| m["id"].to_string())
}

/// The id of the message with `subject` in a list result.
fn by_subject(list: &Value, subject: &str) -> String {
    id_of(list["messages"].as_array().unwrap().iter().find(|m| m["subject"] == subject).unwrap_or_else(|| panic!("no {subject}")))
}

fn flags(srv: &FakeServer, folder: &str, id: &str) -> Vec<String> {
    srv.messages(folder).into_iter().find(|(uid, _, _)| uid.to_string() == id).map(|m| m.1).unwrap_or_default()
}

#[test]
fn every_tool_against_a_local_fake_server() {
    let srv = FakeServer::start(Config::default());
    srv.add_message("INBOX", fakeserver::synth_plain(1, "Ann Lee <ann@example.org>", "Quarterly planning", "Can we meet on the 15th?"), &[]);
    srv.add_message("INBOX", fakeserver::synth_reply(2, "David Roe <david@example.org>", "Re: Quarterly planning", "The 15th works.", &[1]), &["\\Seen"]);
    srv.add_message("INBOX", fakeserver::synth_with_attachment(3, "Hannah Weber <hannah@example.org>", "Survey results", "The report is attached."), &["\\Seen"]);
    srv.add_message("INBOX", fakeserver::synth_html(4, "News <news@example.com>", "Weekly news", "Hello"), &["\\Seen"]);

    let sb = Sandbox::new("mail");
    store_account(&sb, &srv);
    let listener = sb.listen("lite-mail");
    let mut c = sb.start(BIN);

    let status = sb.ok(&mut c, "mail_status", json!({}));
    assert_eq!(status["configured"], true);
    assert!(!status.to_string().contains(r#""password":"test""#), "no password in the status");

    let synced = sb.ok(&mut c, "mail_sync", json!({}));
    assert_eq!(synced["total"], 4, "{synced}");
    let list = sb.ok(&mut c, "mail_list", json!({}));
    assert_eq!(list["total"], 4);
    let threads = sb.ok(&mut c, "mail_list", json!({ "threads": true }));
    assert_eq!(threads["total"], 3, "the two planning messages are one conversation");
    let unread = sb.ok(&mut c, "mail_list", json!({ "filter": "unread" }));
    assert_eq!(unread["messages"].as_array().unwrap().len(), 1);

    // Read: the text and the attachment list; save the attachment.
    let survey = by_subject(&list, "Survey results");
    let read = sb.ok(&mut c, "mail_read", json!({ "id": survey }));
    assert!(read["text"].as_str().unwrap().contains("attached"));
    assert_eq!(read["attachments"].as_array().unwrap().len(), 1);
    let saved = sb.ok(&mut c, "mail_save_attachment", json!({ "id": survey }));
    let path = saved["path"].as_str().unwrap();
    assert!(path.starts_with("Downloads/"), "{path}");
    assert!(sb.home().join(path).is_file());

    let found = sb.ok(&mut c, "mail_search", json!({ "query": "planning" }));
    assert_eq!(found["messages"].as_array().unwrap().len(), 2);
    let conv = sb.ok(&mut c, "mail_thread", json!({ "id": id_of(&found["messages"][0]) }));
    assert_eq!(conv["messages"].as_array().unwrap().len(), 2);

    // Mark, on the server too.
    let first = by_subject(&list, "Quarterly planning");
    sb.ok(&mut c, "mail_mark", json!({ "id": first, "seen": true, "flagged": true }));
    let f = flags(&srv, "INBOX", &first);
    assert!(f.iter().any(|x| x == "\\Seen") && f.iter().any(|x| x == "\\Flagged"), "{f:?}");
    let starred = sb.ok(&mut c, "mail_list", json!({ "folder": "starred" }));
    assert_eq!(starred["messages"].as_array().unwrap().len(), 1);

    // A reply as a draft, then sent: the fake SMTP server gets it.
    let draft = sb.ok(&mut c, "mail_reply", json!({ "id": first, "body": "See you then." }));
    assert_eq!(draft["subject"], "Re: Quarterly planning");
    assert!(draft["to"][0].as_str().unwrap().contains("ann@example.org"));
    let drafts = sb.ok(&mut c, "mail_drafts", json!({}));
    assert_eq!(drafts["drafts"].as_array().unwrap().len(), 1);
    let sent = sb.ok(&mut c, "mail_send", json!({ "draft_id": draft["draft_id"] }));
    assert_eq!(sent["sent"], true);
    assert_eq!(sent["reply"], true);
    let out = srv.sent();
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].rcpt, ["ann@example.org"]);
    let data = String::from_utf8_lossy(&out[0].data);
    assert!(data.contains("In-Reply-To:") && data.contains("See you then."));
    assert_eq!(srv.messages("Sent").len(), 1, "a copy is kept in Sent");
    let drafts = sb.ok(&mut c, "mail_drafts", json!({}));
    assert_eq!(drafts["drafts"].as_array().unwrap().len(), 0, "the sent draft is gone");
    assert!(flags(&srv, "INBOX", &first).iter().any(|x| x == "\\Answered"));

    // A send with a file from the home; Bcc stays out of the headers.
    std::fs::write(sb.home().join("notes.txt"), "hello").unwrap();
    sb.ok(&mut c, "mail_send", json!({ "to": ["bob@example.net"], "bcc": "carla@example.net", "subject": "Notes", "body": "Attached.", "attachments": ["notes.txt"] }));
    let out = srv.sent();
    assert_eq!(out[1].rcpt, ["bob@example.net", "carla@example.net"]);
    let data = String::from_utf8_lossy(&out[1].data);
    assert!(!data.contains("carla@example.net"), "Bcc never reaches the headers");
    assert!(data.contains("notes.txt"));
    assert!(sb.err(&mut c, "mail_send", json!({ "to": ["x@example.net"] })).contains("empty"));

    // Archive, delete (to Trash only), move back.
    sb.ok(&mut c, "mail_archive", json!({ "id": by_subject(&list, "Weekly news") }));
    assert_eq!(srv.messages("Archive").len(), 1);
    sb.ok(&mut c, "mail_delete", json!({ "id": survey }));
    assert_eq!(srv.messages("Trash").len(), 1);
    let trash = sb.ok(&mut c, "mail_list", json!({ "folder": "Trash" }));
    let in_trash = id_of(&trash["messages"][0]);
    assert!(sb.err(&mut c, "mail_delete", json!({ "folder": "Trash", "id": in_trash })).contains("Trash"));
    sb.ok(&mut c, "mail_move", json!({ "folder": "Trash", "id": in_trash, "to": "INBOX" }));
    assert_eq!(srv.messages("Trash").len(), 0);

    // The window and the widgets were told.
    assert!(listener.messages().iter().any(|m| m == "refresh"));
}
