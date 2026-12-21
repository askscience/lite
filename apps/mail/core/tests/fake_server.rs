//! The real IMAP/SMTP client (imap::Conn, mail::test_connection, mail::send)
//! against the in-process fake server. Run with `--features fake-server`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use lite_compat::errors::AppError;
use lite_mail_core::fakeserver::{self, Config, FakeServer};
use lite_mail_core::imap::{Conn, IdleEnd};
use lite_mail_core::mail;

const ANN: &str = "Ann Lee <ann@example.com>";
const BOB: &str = "Bob Stone <bob@example.com>";

/// Unwrap, showing the server's command log on failure.
fn ok<T>(srv: &FakeServer, r: Result<T, AppError>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!("{e}\nIMAP commands:\n{}", srv.commands().join("\n")),
    }
}

fn seeded(cfg: Config) -> FakeServer {
    let srv = FakeServer::start(cfg);
    srv.add_message("INBOX", fakeserver::synth_plain(1, ANN, "Lunch on Friday?", "Are you free at noon?"), &["\\Seen"]);
    srv.add_message("INBOX", fakeserver::synth_html(2, BOB, "Weekly digest", "Here is what happened this week."), &[]);
    srv.add_message("INBOX", fakeserver::synth_with_attachment(3, ANN, "Quarterly report", "The report is attached."), &[]);
    srv
}

fn connect(srv: &FakeServer) -> Conn {
    ok(srv, Conn::connect(&srv.account()))
}

fn has_command(srv: &FakeServer, prefix: &str) -> bool {
    srv.commands().iter().any(|c| c.to_ascii_uppercase().starts_with(prefix))
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime")
}

#[test]
fn login_lists_folders_with_special_use_and_counts() {
    let srv = seeded(Config::default());
    let mut c = connect(&srv);
    for cap in ["IDLE", "MOVE", "UIDPLUS", "CONDSTORE", "SPECIAL-USE"] {
        assert!(c.has(cap), "missing {cap} in {:?}", c.caps);
    }
    let folders = ok(&srv, c.list_folders());
    let role = |name: &str| folders.iter().find(|f| f.name == name).map(|f| f.special_use.clone());
    assert_eq!(role("INBOX").as_deref(), Some(""));
    assert_eq!(role("Sent").as_deref(), Some("\\Sent"));
    assert_eq!(role("Drafts").as_deref(), Some("\\Drafts"));
    assert_eq!(role("Trash").as_deref(), Some("\\Trash"));
    assert_eq!(role("Archive").as_deref(), Some("\\Archive"));
    assert_eq!(role("Junk").as_deref(), Some("\\Junk"));
    let inbox = folders.iter().find(|f| f.name == "INBOX").unwrap();
    assert_eq!((inbox.total, inbox.unread), (3, 2));
    assert_eq!(srv.logins(), 1);
    assert!(srv.commands().iter().any(|c| c.starts_with("LOGIN") && c.ends_with("[redacted]") && !c.contains("test")));
    c.logout();
}

#[test]
fn special_use_can_be_switched_off() {
    let srv = seeded(Config { special_use: false, ..Config::default() });
    let mut c = connect(&srv);
    assert!(!c.has("SPECIAL-USE"));
    let folders = ok(&srv, c.list_folders());
    assert!(folders.iter().all(|f| f.special_use.is_empty()), "{folders:?}");
    assert_eq!(folders.len(), 6);
}

#[test]
fn status_select_and_uid_searches() {
    let srv = seeded(Config::default());
    let mut c = connect(&srv);
    let st = ok(&srv, c.status("INBOX"));
    assert_eq!((st.exists, st.unseen, st.uidnext), (3, 2, 4));
    assert_eq!(st.uidvalidity, srv.uidvalidity("INBOX"));
    assert!(st.highest_modseq > 0);
    let sel = ok(&srv, c.select("INBOX"));
    assert_eq!((sel.exists, sel.uidnext, sel.uidvalidity), (3, 4, st.uidvalidity));
    assert_eq!(sel.highest_modseq, st.highest_modseq);
    assert!(has_command(&srv, "SELECT INBOX (CONDSTORE)"), "{:?}", srv.commands());
    assert_eq!(ok(&srv, c.all_uids()), vec![1, 2, 3]);
    assert_eq!(ok(&srv, c.uids_in("2:*")), vec![2, 3]);
    // Like real servers, `n:*` past the last UID still returns the last one.
    assert_eq!(ok(&srv, c.uids_in("10:*")), vec![3]);
}

#[test]
fn fetches_meta_bodies_headers_and_changed_flags() {
    let srv = seeded(Config::default());
    let mut c = connect(&srv);
    let sel = ok(&srv, c.select("INBOX"));
    let stored = srv.messages("INBOX");

    let meta = ok(&srv, c.fetch_meta("1:3"));
    assert_eq!(meta.iter().map(|m| m.uid).collect::<Vec<_>>(), vec![1, 2, 3]);
    assert!(meta[0].has_flag("\\Seen") && !meta[1].has_flag("\\Seen"));
    assert_eq!(meta[2].size as usize, stored[2].2.len());
    assert!(meta.iter().all(|m| m.raw.is_none()));

    let full = ok(&srv, c.fetch_full("2:3"));
    assert_eq!(full.len(), 2);
    assert_eq!(full[0].raw.as_deref(), Some(&stored[1].2[..]));
    assert_eq!(full[1].raw.as_deref(), Some(&stored[2].2[..]));
    // BODY.PEEK[] leaves \Seen alone.
    assert!(srv.messages("INBOX")[1].1.is_empty());

    let headers = ok(&srv, c.fetch_headers("1"));
    let head = headers[0].raw.clone().unwrap();
    assert!(head.starts_with(b"From: ") && head.ends_with(b"\r\n\r\n"));
    assert!(!head.windows(12).any(|w| w == b"Are you free"));

    // CHANGEDSINCE: only what moved after the checkpoint.
    srv.set_flags("INBOX", 2, &["\\Flagged"]);
    let changed = ok(&srv, c.fetch_flags("1:*", Some(sel.highest_modseq)));
    assert_eq!(changed.len(), 1, "{changed:?}");
    assert_eq!(changed[0].uid, 2);
    assert!(changed[0].has_flag("\\Flagged"));
    assert!(changed[0].modseq > sel.highest_modseq);
    let all = ok(&srv, c.fetch_flags("1:*", None));
    assert_eq!(all.len(), 3);
}

#[test]
fn stores_and_removes_flags() {
    let srv = seeded(Config::default());
    let mut c = connect(&srv);
    ok(&srv, c.store("INBOX", &[2, 3], "\\Seen", true));
    ok(&srv, c.store("INBOX", &[2], "\\Flagged", true));
    ok(&srv, c.store("INBOX", &[1], "\\Seen", false));
    let flags: Vec<Vec<String>> = srv.messages("INBOX").into_iter().map(|m| m.1).collect();
    assert!(flags[0].is_empty(), "{flags:?}");
    assert!(flags[1].contains(&"\\Seen".to_string()) && flags[1].contains(&"\\Flagged".to_string()));
    assert_eq!(flags[2], vec!["\\Seen".to_string()]);
    assert!(has_command(&srv, "UID STORE 2:3 +FLAGS"), "{:?}", srv.commands());
}

#[test]
fn moves_with_move() {
    let srv = seeded(Config::default());
    let mut c = connect(&srv);
    ok(&srv, c.move_uids("INBOX", "Archive", &[1, 3]));
    assert_eq!(srv.messages("INBOX").iter().map(|m| m.0).collect::<Vec<_>>(), vec![2]);
    let archived = srv.messages("Archive");
    assert_eq!(archived.len(), 2);
    assert_eq!(archived[0].1, vec!["\\Seen".to_string()]);
    assert!(has_command(&srv, "UID MOVE"), "{:?}", srv.commands());
    // The connection's view followed the EXPUNGEs.
    assert_eq!(ok(&srv, c.all_uids()), vec![2]);
}

#[test]
fn moves_without_move_by_copy_and_expunge() {
    let srv = seeded(Config { move_command: false, ..Config::default() });
    let mut c = connect(&srv);
    assert!(!c.has("MOVE"));
    ok(&srv, c.move_uids("INBOX", "Trash", &[2]));
    assert_eq!(srv.messages("INBOX").iter().map(|m| m.0).collect::<Vec<_>>(), vec![1, 3]);
    assert_eq!(srv.messages("Trash").len(), 1);
    assert!(has_command(&srv, "UID COPY"), "{:?}", srv.commands());
    assert!(has_command(&srv, "EXPUNGE"));
    assert!(!has_command(&srv, "UID MOVE"));
}

#[test]
fn expunges_uids() {
    let srv = seeded(Config::default());
    let mut c = connect(&srv);
    ok(&srv, c.expunge_uids("INBOX", &[1, 2]));
    assert_eq!(srv.messages("INBOX").iter().map(|m| m.0).collect::<Vec<_>>(), vec![3]);
    assert_eq!(ok(&srv, c.all_uids()), vec![3]);
}

#[test]
fn appends_with_uidplus() {
    let srv = seeded(Config::default());
    let mut c = connect(&srv);
    let raw = fakeserver::synth_plain(10, "Sam Rivera <sam@example.com>", "Draft", "Not done yet");
    let uid = ok(&srv, c.append("Drafts", &["\\Draft", "\\Seen"], raw.clone()));
    let drafts = srv.messages("Drafts");
    assert_eq!(uid, Some(drafts[0].0));
    assert_eq!(drafts[0].2, raw);
    assert!(drafts[0].1.contains(&"\\Draft".to_string()));
    assert!(!has_command(&srv, "UID SEARCH HEADER"));
}

#[test]
fn appends_without_uidplus_finds_the_uid_by_message_id() {
    let srv = seeded(Config { uidplus: false, ..Config::default() });
    let mut c = connect(&srv);
    srv.add_message("Sent", fakeserver::synth_plain(20, ANN, "Older", "x"), &["\\Seen"]);
    let raw = fakeserver::synth_plain(21, "Sam Rivera <sam@example.com>", "Hello", "Hi there");
    let uid = ok(&srv, c.append("Sent", &["\\Seen"], raw));
    assert_eq!(uid, Some(2));
    assert!(has_command(&srv, "UID SEARCH HEADER MESSAGE-ID"), "{:?}", srv.commands());
}

#[test]
fn creates_folders() {
    let srv = seeded(Config::default());
    let mut c = connect(&srv);
    ok(&srv, c.create_folder("Projects/2027"));
    assert!(srv.folders().contains(&"Projects/2027".to_string()));
    let folders = ok(&srv, c.list_folders());
    assert!(folders.iter().any(|f| f.name == "Projects/2027"));
    assert!(c.create_folder("Projects/2027").is_err());
}

#[test]
fn idle_reports_new_mail_and_wakes() {
    let srv = Arc::new(seeded(Config::default()));
    let mut c = connect(&srv);
    ok(&srv, c.select("INBOX"));
    let wake = Arc::new(AtomicBool::new(false));

    let pusher = {
        let srv = srv.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(300));
            srv.add_message("INBOX", fakeserver::synth_plain(30, BOB, "New one", "Fresh"), &[])
        })
    };
    let started = Instant::now();
    let end = ok(&srv, c.idle(&wake, Duration::from_secs(20)));
    let new_uid = pusher.join().unwrap();
    assert_eq!(end, IdleEnd::Changed);
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    assert_eq!(ok(&srv, c.uids_in(&format!("{new_uid}:*"))), vec![new_uid]);

    // A flag change made elsewhere also ends the IDLE.
    let flagger = {
        let srv = srv.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(300));
            srv.set_flags("INBOX", 1, &["\\Seen", "\\Flagged"]);
        })
    };
    assert_eq!(ok(&srv, c.idle(&wake, Duration::from_secs(20))), IdleEnd::Changed);
    flagger.join().unwrap();

    let waker = {
        let wake = wake.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(300));
            wake.store(true, Ordering::SeqCst);
        })
    };
    let started = Instant::now();
    assert_eq!(ok(&srv, c.idle(&wake, Duration::from_secs(20))), IdleEnd::Woken);
    assert!(started.elapsed() < Duration::from_secs(5));
    waker.join().unwrap();
    wake.store(false, Ordering::SeqCst);

    assert_eq!(ok(&srv, c.idle(&wake, Duration::from_millis(1500))), IdleEnd::Timeout);
    ok(&srv, c.noop());
    assert_eq!(ok(&srv, c.all_uids()).len(), 4);
    assert!(srv.commands().iter().filter(|c| c.as_str() == "DONE").count() >= 4);
}

#[test]
fn without_idle_the_status_shows_new_mail() {
    let srv = seeded(Config { idle: false, ..Config::default() });
    let mut c = connect(&srv);
    assert!(!c.has("IDLE"));
    let before = ok(&srv, c.status("INBOX"));
    srv.add_message("INBOX", fakeserver::synth_plain(40, ANN, "Poll me", "x"), &[]);
    let after = ok(&srv, c.status("INBOX"));
    assert_eq!(after.exists, before.exists + 1);
    assert_eq!(after.uidnext, before.uidnext + 1);
    // IDLE is refused when not advertised.
    ok(&srv, c.select("INBOX"));
    assert!(c.idle(&Arc::new(AtomicBool::new(false)), Duration::from_secs(2)).is_err());
}

#[test]
fn without_condstore_there_is_no_modseq() {
    let srv = seeded(Config { condstore: false, ..Config::default() });
    let mut c = connect(&srv);
    assert!(!c.has("CONDSTORE"));
    let st = ok(&srv, c.status("INBOX"));
    assert_eq!(st.highest_modseq, 0);
    let sel = ok(&srv, c.select("INBOX"));
    assert_eq!(sel.highest_modseq, 0);
    assert!(!has_command(&srv, "SELECT INBOX (CONDSTORE)"));
    let flags = ok(&srv, c.fetch_flags("1:*", None));
    assert_eq!(flags.len(), 3);
    assert!(flags.iter().all(|f| f.modseq == 0));
}

#[test]
fn expunges_elsewhere_reach_the_selected_connection() {
    let srv = seeded(Config::default());
    let mut c = connect(&srv);
    ok(&srv, c.select("INBOX"));
    srv.expunge("INBOX", 2);
    ok(&srv, c.noop());
    assert_eq!(ok(&srv, c.all_uids()), vec![1, 3]);
    let meta = ok(&srv, c.fetch_meta("1:*"));
    assert_eq!(meta.iter().map(|m| m.uid).collect::<Vec<_>>(), vec![1, 3]);
}

#[test]
fn a_new_uidvalidity_ends_the_connection() {
    let srv = seeded(Config::default());
    let mut c = connect(&srv);
    let old = ok(&srv, c.select("INBOX")).uidvalidity;
    srv.expunge("INBOX", 1);
    srv.reset_uidvalidity("INBOX");
    assert!(c.all_uids().is_err());
    let mut c = connect(&srv);
    let sel = ok(&srv, c.select("INBOX"));
    assert_ne!(sel.uidvalidity, old);
    assert_eq!(ok(&srv, c.all_uids()), vec![1, 2]);
}

#[test]
fn test_connection_checks_the_password() {
    let srv = seeded(Config::default());
    let rt = runtime();
    rt.block_on(mail::test_connection(srv.account())).expect("good credentials");
    let mut wrong = srv.account();
    wrong.password = "nope".into();
    let err = rt.block_on(mail::test_connection(wrong)).expect_err("wrong password must fail");
    assert!(err.to_string().contains("IMAP connection failed"), "{err}");
    assert_eq!(srv.logins(), 1);
}

#[test]
fn send_delivers_one_message_to_every_recipient() {
    let srv = FakeServer::start(Config::default());
    let rt = runtime();
    let out = mail::Outgoing {
        to: vec!["ann@example.com".into()],
        cc: vec!["bob@example.com".into()],
        bcc: vec!["carol@example.com".into()],
        subject: "Plan for Monday".into(),
        text: "See you at 9.\n.\nA line with a single dot above.".into(),
        ..Default::default()
    };
    let sent = rt.block_on(mail::send(srv.account(), "local", out)).expect("send");
    assert!(sent.sent);
    let got = srv.sent();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].from, "sam@example.com");
    assert_eq!(got[0].rcpt, vec!["ann@example.com", "bob@example.com", "carol@example.com"]);
    let parsed = mail_parser::MessageParser::new().parse(&got[0].data).expect("parse sent data");
    assert_eq!(parsed.subject(), Some("Plan for Monday"));
    assert_eq!(parsed.message_id(), Some(sent.message_id.as_str()));
    let body = parsed.body_text(0).unwrap_or_default().into_owned();
    assert!(body.contains("\n.\n") || body.contains("\r\n.\r\n"), "dot-unstuffing: {body:?}");

    let mut wrong = srv.account();
    wrong.password = "nope".into();
    let other = mail::Outgoing { to: vec!["ann@example.com".into()], subject: "Nope".into(), text: "x".into(), ..Default::default() };
    assert!(rt.block_on(mail::send(wrong, "local", other)).is_err());
    assert_eq!(srv.sent().len(), 1);
}

/// Known bug (mail::build_raw): "Name <email>" recipients, as
/// compose::reply_recipients produces them, are written as
/// `To: <Ann Lee <ann@example.com>>` and the envelope gets
/// `RCPT TO:<Ann Lee <ann@example.com>`. Un-ignore once fixed.
#[test]
fn send_keeps_display_names_apart_from_addresses() {
    let srv = FakeServer::start(Config::default());
    let out = mail::Outgoing {
        to: vec!["Ann Lee <ann@example.com>".into()],
        subject: "Names".into(),
        text: "x".into(),
        ..Default::default()
    };
    runtime().block_on(mail::send(srv.account(), "local", out)).expect("send");
    let got = srv.sent();
    assert_eq!(got[0].rcpt, vec!["ann@example.com"]);
    let parsed = mail_parser::MessageParser::new().parse(&got[0].data).unwrap();
    let to = parsed.to().and_then(|a| a.first()).unwrap();
    assert_eq!((to.name(), to.address()), (Some("Ann Lee"), Some("ann@example.com")));
}

/// Known bug (mail::send): the Bcc header travels in the DATA, so every
/// recipient can read the blind copies. Un-ignore once fixed.
#[test]
fn send_does_not_leak_bcc() {
    let srv = FakeServer::start(Config::default());
    let out = mail::Outgoing {
        to: vec!["ann@example.com".into()],
        bcc: vec!["carol@example.com".into()],
        subject: "Blind".into(),
        text: "x".into(),
        ..Default::default()
    };
    runtime().block_on(mail::send(srv.account(), "local", out)).expect("send");
    let got = srv.sent();
    assert_eq!(got[0].rcpt, vec!["ann@example.com", "carol@example.com"]);
    let data = String::from_utf8_lossy(&got[0].data).to_ascii_lowercase();
    assert!(!data.contains("bcc:"), "{data}");
}

#[test]
fn synthetic_messages_parse() {
    let html = mail::parse_message("1", &fakeserver::synth_html(5, BOB, "Digest", "Hello")).unwrap();
    let h = html["html"].as_str().unwrap();
    for needle in ["<img src=\"https://", "<h1>", "<ul>", "<table", "<a href=", "<blockquote>"] {
        assert!(h.contains(needle), "{needle} missing");
    }
    assert_eq!(html["text"].as_str().unwrap().trim(), "Hello");
    let att = mail::parse_message("2", &fakeserver::synth_with_attachment(6, ANN, "Report", "Attached")).unwrap();
    assert_eq!(att["attachments"][0]["filename"], "report-6.pdf");
    assert_eq!(att["attachments"][0]["content_type"], "application");
    let reply = mail::parse_message("3", &fakeserver::synth_reply(9, ANN, "Re: Plan", "Yes", &[7, 8])).unwrap();
    assert_eq!(reply["message_id"], fakeserver::synth_message_id(9));
    assert_eq!(reply["in_reply_to"], fakeserver::synth_message_id(8));
    assert_eq!(reply["references"][0], fakeserver::synth_message_id(7));
    let a = mail::parse_message("4", &fakeserver::synth_plain(1, ANN, "a", "a")).unwrap();
    let b = mail::parse_message("5", &fakeserver::synth_plain(2, ANN, "b", "b")).unwrap();
    assert!(a["date"].as_str().unwrap() < b["date"].as_str().unwrap());
}
