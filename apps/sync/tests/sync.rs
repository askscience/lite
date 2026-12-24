//! Whole services against each other, in one process and on 127.0.0.1 only: each with
//! its own folders, finding each other as they would on a local network, or through a
//! relay of the test's own. Nothing leaves the machine.

mod common;

use std::collections::BTreeMap;
use std::time::Duration;

use common::*;
use lite_compat::db::{Db, Value};
use lite_sync::net::{self, Way};
use lite_sync_core::config::Config;
use lite_sync_core::crypto::random;
use lite_sync_core::id::Id;
use lite_sync_core::status::{Hand, HandTrouble, Pairing, State, Trouble};
use tokio::time::sleep;

#[test]
fn a_code_pairs_two_and_their_settings_follow_each_other() {
    test(async {
        let (a, mut b) = (Pc::new("Desk", None), Pc::new("Netbook", None));
        a.put("settings.conf", "dock=0\ndock_size=2\nlock_after=30\n");
        a.put("ai.json", r#"{"openai_api_key":"SECRET"}"#);
        // The MCP servers: their secrets, and commands that would run there.
        a.put("mcp.json", r#"{"servers":[{"id":"x","command":"SECRET-program","env":{"KEY":"SECRET"}}]}"#);
        a.put("mcp-tokens.json", r#"{"x":{"access":"SECRET"}}"#);
        a.put("theme.json", r##"{"extends":"light","palette":{"accent":"#c0ffee"}}"##);
        b.put("settings.conf", "dock=1\nwindow_menu=single\ndock_size=0\n");
        pair(&a, &b).await;
        // Paired, and nothing travels until it is chosen, on both.
        a.say("item settings 1");
        a.say("item themes 1");
        a.until("items", |a| a.status().items.len() == 2).await;
        sleep(Duration::from_secs(1)).await;
        assert_eq!(b.text("theme.json"), "");
        assert!(b.text("settings.conf").contains("dock=1"));
        b.say("item settings 1");
        b.until("a's change", |b| b.text("settings.conf").contains("dock=0")).await;
        a.until("b's change", |a| a.text("settings.conf").contains("window_menu=single")).await;
        assert!(a.text("settings.conf").contains("dock_size=2") && b.text("settings.conf").contains("dock_size=0"));
        assert!(!b.text("settings.conf").contains("lock_after"));
        assert_eq!(b.text("theme.json"), "");
        b.say("item themes 1");
        b.until("the theme", |b| b.text("theme.json").contains("c0ffee")).await;
        // A change made now arrives now, is told to the apps once, and does not bounce.
        let (ta, tb) = (a.told.get(), b.told.get());
        b.put("settings.conf", &b.text("settings.conf").replace("dock=0", "dock=1"));
        a.until("live", |a| a.text("settings.conf").contains("dock=1")).await;
        sleep(Duration::from_secs(2)).await;
        assert_eq!((a.told.get(), b.told.get()), (ta + 1, tb));
        // Apart, both change something; back, both have both.
        b.stop().await;
        a.until("away", |_| true).await;
        a.put("settings.conf", &format!("{}gap=9\n", a.text("settings.conf")));
        b.put("settings.conf", &b.text("settings.conf").replace("window_menu=single", "window_menu=off"));
        a.put("themes/mine.json", r#"{"name":"Mine","dock":{"radius":3}}"#);
        sleep(Duration::from_secs(1)).await;
        b.start();
        b.until("what was missed", |b| b.text("settings.conf").contains("gap=9") && b.text("themes/mine.json").contains("Mine")).await;
        a.until("what b did alone", |a| a.text("settings.conf").contains("window_menu=off")).await;
        // The secrets are nowhere on b, in no file, and the servers neither.
        assert!(!b.file("mcp.json").exists() && !b.file("mcp-tokens.json").exists());
        let mut dirs = vec![b.dir.path().to_path_buf()];
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                match e.file_type().unwrap().is_dir() {
                    true => dirs.push(e.path()),
                    false => assert!(!String::from_utf8_lossy(&std::fs::read(e.path()).unwrap()).contains("SECRET"), "{:?}", e.path()),
                }
            }
        }
    });
}

#[test]
fn a_third_one_joins_and_is_removed() {
    test(async {
        let (a, b, c) = (Pc::new("A", None), Pc::new("B", None), Pc::new("C", None));
        for p in [&a, &b, &c] {
            p.say("item settings 1");
        }
        pair(&a, &b).await;
        // b brings c in; a hears of it.
        pair(&b, &c).await;
        for p in [&a, &c] {
            p.until("everybody", |p| p.status().computers.iter().filter(|c| c.state == State::Synced).count() == 2).await;
        }
        c.put("settings.conf", "gap=1\n");
        a.until("c's change", |a| a.text("settings.conf").contains("gap=1")).await;
        let before = a.id_of("C");
        a.say(&format!("remove {before}"));
        a.until("removed", |a| a.status().computers.len() == 1).await;
        b.until("b heard", |b| b.status().computers.len() == 1).await;
        c.until("c is told", |c| c.status().computers.is_empty()).await;
        c.until("and why", |c| c.status().pairing == Pairing::Failed { why: Trouble::Removed }).await;
        a.put("settings.conf", "gap=2\n");
        b.until("a's change", |b| b.text("settings.conf").contains("gap=2")).await;
        sleep(Duration::from_secs(2)).await;
        // It keeps what it had, and gets nothing more.
        assert!(c.text("settings.conf").contains("gap=1"));
        // Paired again it is a new computer; the group of two takes it in, though it is c
        // that shows the code.
        pair(&c, &a).await;
        assert_ne!(a.id_of("C"), before);
        c.until("the news", |c| c.text("settings.conf").contains("gap=2")).await;
        b.until("c is back", |b| b.status().computers.len() == 2).await;
        // And leaves by itself.
        c.say("leave");
        for p in [&a, &b] {
            p.until("c left", |p| p.status().computers.len() == 1).await;
        }
        c.until("alone", |c| c.status().computers.is_empty()).await;
    });
}

/// A setting changed on each reaches the other. (`n` up to 39: a gap is 40 at most.)
async fn in_step(a: &Pc, b: &Pc, n: u32) {
    for (x, y, n) in [(a, b, n), (b, a, n + 1)] {
        x.put("settings.conf", &format!("gap={n}\n"));
        y.until("the change", |y| y.text("settings.conf").contains(&format!("gap={n}\n"))).await;
    }
    for p in [a, b] {
        assert_eq!(p.status().computers.len(), 1, "{}: nobody left over", p.name);
        assert!(p.on_the_network());
    }
}

fn two() -> (Pc, Pc) {
    let two = (Pc::new("A", None), Pc::new("B", None));
    for p in [&two.0, &two.1] {
        p.say("item settings 1");
    }
    two
}

#[test]
fn of_two_one_is_removed_and_paired_again() {
    test(async {
        let (a, b) = two();
        pair(&a, &b).await;
        in_step(&a, &b, 10).await;
        // Both are on: it is told, though nobody is left to stay on the network for.
        for (n, removed_shows) in [(20, false), (30, true)] {
            let before = a.id_of("B");
            a.say(&format!("remove {before}"));
            b.until("told", |b| b.status().computers.is_empty() && b.status().pairing == Pairing::Failed { why: Trouble::Removed }).await;
            a.alone().await;
            b.alone().await;
            if removed_shows { pair(&b, &a).await } else { pair(&a, &b).await }
            assert_ne!(a.id_of("B"), before);
            in_step(&a, &b, n).await;
        }
        // And without waiting for the word to arrive.
        a.say(&format!("remove {}", a.id_of("B")));
        a.until("removed", |a| a.status().computers.is_empty()).await;
        pair(&b, &a).await;
        in_step(&a, &b, 5).await;
    });
}

#[test]
fn of_two_one_is_removed_while_it_is_off() {
    test(async {
        let (a, mut b) = two();
        pair(&a, &b).await;
        for (n, removed_shows) in [(20, false), (30, true)] {
            b.stop().await;
            a.say(&format!("remove {}", a.id_of("B")));
            a.alone().await;
            // Back, it finds nobody: a is not on the network.
            b.start();
            b.until("back", |b| b.on_the_network()).await;
            sleep(Duration::from_secs(2)).await;
            assert!(matches!(&b.status().computers[..], [c] if c.name == "A" && c.state == State::Away), "{:?}", b.status());
            assert!(!a.on_the_network());
            if removed_shows { pair(&b, &a).await } else { pair(&a, &b).await }
            in_step(&a, &b, n).await;
        }
        // Or it leaves by itself first.
        b.stop().await;
        a.say(&format!("remove {}", a.id_of("B")));
        a.alone().await;
        b.start();
        b.until("back", |b| b.status().computers.len() == 1).await;
        b.say("leave");
        b.alone().await;
        pair(&b, &a).await;
        in_step(&a, &b, 5).await;
    });
}

#[test]
fn a_removed_one_hears_it_when_it_is_back() {
    test(async {
        let (a, mut b) = two();
        pair(&a, &b).await;
        b.stop().await;
        a.say(&format!("remove {}", a.id_of("B")));
        a.alone().await;
        // a is in another group by now, as one that was taken in.
        let c = Pc::new("C", None);
        pair(&c, &a).await;
        b.start();
        b.until("told", |b| b.status().computers.is_empty() && b.status().pairing == Pairing::Failed { why: Trouble::Removed }).await;
        b.alone().await;
        assert_eq!((a.status().computers.len(), c.status().computers.len()), (1, 1));
    });
}

#[test]
fn of_two_one_leaves() {
    test(async {
        let (a, mut b) = two();
        pair(&a, &b).await;
        for (n, left_shows) in [(20, true), (30, false)] {
            // b is on and hears it; then it is off.
            a.say("leave");
            a.alone().await;
            b.alone().await;
            if left_shows { pair(&a, &b).await } else { pair(&b, &a).await }
            in_step(&a, &b, n).await;
            b.stop().await;
            a.say("leave");
            a.alone().await;
            b.start();
            b.until("back", |b| b.on_the_network()).await;
            assert_eq!(b.status().computers.len(), 1);
            if left_shows { pair(&a, &b).await } else { pair(&b, &a).await }
            in_step(&a, &b, n + 5).await;
        }
    });
}

#[test]
fn a_code_is_good_once_and_a_no_is_a_no() {
    test(async {
        let (a, b, c) = (Pc::new("A", None), Pc::new("B", None), Pc::new("C", None));
        let (code1, link) = code(&a).await;
        b.say(&format!("join {link}"));
        compare(&a, &b).await;
        // Somebody else with the same code comes too late.
        c.say(&format!("join {link}"));
        sleep(Duration::from_secs(1)).await;
        assert_eq!(c.status().pairing, Pairing::Joining);
        b.say("no");
        a.until("the no", |a| a.status().pairing == Pairing::Failed { why: Trouble::Refused }).await;
        assert!(a.status().computers.is_empty() && b.status().computers.is_empty());
        // The code went with it, and a wrong one finds nobody.
        b.say(&format!("join {code1}"));
        for p in [&b, &c] {
            p.until("not found", |p| p.status().pairing == Pairing::Failed { why: Trouble::Unfound }).await;
        }
        b.say("join 12345");
        b.until("no code", |b| b.status().pairing == Pairing::Failed { why: Trouble::Code }).await;
    });
}

#[test]
fn a_stranger_gets_not_a_byte() {
    test(async {
        let (a, b) = (Pc::new("A", None), Pc::new("B", None));
        pair(&a, &b).await;
        let id: Id = b.id_of("A").parse().unwrap();
        let port: u16 = std::fs::read_to_string(a.dir.path().join("data/port")).unwrap().parse().unwrap();
        let way = Way { loopback: true, ..Way::default() };
        let ep = net::bind(&random(), 0, &[], &way, None).await.unwrap();
        let to = net::route(&ep, &way, &id, &[([127, 0, 0, 1], port).into()], "").unwrap();
        // It knows the address and the key, and speaks the protocol.
        if let Ok(conn) = ep.connect(to, net::SYNC).await {
            if let Ok((mut tx, mut rx)) = conn.open_bi().await {
                let _ = tx.write_all(&[1, 0, 0, 0, 7]).await;
                let mut one = [0; 1];
                assert!(rx.read_exact(&mut one).await.is_err());
            }
            assert!(format!("{:?}", conn.closed().await).contains("ApplicationClose"), "closed by a, with a reason");
        }
        // Nor is another protocol spoken there.
        let to = net::route(&ep, &way, &id, &[([127, 0, 0, 1], port).into()], "").unwrap();
        assert!(ep.connect(to, net::PAIR).await.is_err());
        assert_eq!(a.status().computers.len(), 1);
        ep.close().await;
    });
}

#[test]
fn through_a_relay_when_there_is_no_other_way() {
    test(async {
        let (_map, url, _server) = iroh::test_utils::run_relay_server().await.unwrap();
        let (a, b) = (Pc::new("A", Some(url.as_str())), Pc::new("B", Some(url.as_str())));
        a.put("settings.conf", "dock=0\n");
        for p in [&a, &b] {
            p.say("item settings 1");
        }
        pair(&a, &b).await;
        b.until("the change", |b| b.text("settings.conf").contains("dock=0")).await;
        assert!(b.status().computers[0].relayed);
        b.put("settings.conf", "dock=0\ngap=3\n");
        a.until("and back", |a| a.text("settings.conf").contains("gap=3")).await;
    });
}

#[test]
fn alone_it_is_not_on_the_network() {
    test(async {
        let mut a = Pc::new("A", None);
        a.until("a state", |a| a.status().name == "A").await;
        sleep(Duration::from_secs(1)).await;
        assert!(!a.dir.path().join("data/port").exists(), "no endpoint was made");
        a.say("off");
        a.run.take().unwrap().await.unwrap();
        assert!(!serde_json::from_str::<Config>(&a.text("sync.json")).unwrap().on);
        assert!(!a.dir.path().join("run/sync.json").exists());
    });
}

// ---------- the browser ----------

fn browser_db(p: &Pc) -> Db {
    let dir = p.dir.path().join("browser");
    std::fs::create_dir_all(dir.join("qtwebengine")).unwrap();
    let db = Db::open(&format!("sqlite://{}/browser.db", dir.display())).unwrap();
    for sql in [
        "CREATE TABLE IF NOT EXISTS browser_bookmarks (id TEXT PRIMARY KEY, traveler_id TEXT NOT NULL, url TEXT NOT NULL, title TEXT, created_at TEXT NOT NULL DEFAULT (datetime('now')))",
        "CREATE TABLE IF NOT EXISTS liteaura_history (id TEXT PRIMARY KEY, traveler_id TEXT NOT NULL, url TEXT NOT NULL, mode TEXT NOT NULL, query TEXT, created_at TEXT NOT NULL DEFAULT (datetime('now')))",
    ] {
        db.execute(sql, &[]).unwrap();
    }
    db
}

fn count(db: &Db, sql: &str) -> i64 {
    match db.query(sql, &[]).unwrap()[0][0] {
        Value::Int(n) => n,
        _ => -1,
    }
}

#[test]
fn bookmarks_and_history_go_to_the_other_browser_and_deletions_too() {
    test(async {
        let (a, b) = (Pc::new("A", None), Pc::new("B", None));
        let (da, db) = (browser_db(&a), browser_db(&b));
        pair(&a, &b).await;
        for p in [&a, &b] {
            p.say("item bookmarks 1");
            p.say("item history 1");
        }
        da.execute("INSERT INTO browser_bookmarks (id, traveler_id, url, title) VALUES ('x', 'local', 'https://one.example/', 'One')", &[]).unwrap();
        da.execute("INSERT INTO liteaura_history (id, traveler_id, url, mode) VALUES ('v1', 'local', 'https://seen.example/', 'page')", &[]).unwrap();
        a.say("browser bookmarks");
        b.until("both", |_| count(&db, "SELECT count(*) FROM browser_bookmarks") == 1 && count(&db, "SELECT count(*) FROM liteaura_history") == 1).await;
        db.execute("DELETE FROM browser_bookmarks", &[]).unwrap();
        b.say("browser bookmarks");
        a.until("the deletion", |_| count(&da, "SELECT count(*) FROM browser_bookmarks") == 0).await;
        assert_eq!(count(&da, "SELECT count(*) FROM liteaura_history"), 1);
    });
}

fn cookies(p: &Pc, rows: &[(&str, &str, &str, i64)]) -> Db {
    browser_db(p);
    let db = Db::open(&format!("sqlite://{}", p.dir.path().join("browser/qtwebengine/Cookies").display())).unwrap();
    db.execute(
        "CREATE TABLE cookies (creation_utc INTEGER NOT NULL, host_key TEXT NOT NULL, top_frame_site_key TEXT NOT NULL, name TEXT NOT NULL, value TEXT NOT NULL, encrypted_value BLOB NOT NULL, path TEXT NOT NULL, expires_utc INTEGER NOT NULL, is_secure INTEGER NOT NULL, is_httponly INTEGER NOT NULL, last_access_utc INTEGER NOT NULL, has_expires INTEGER NOT NULL, is_persistent INTEGER NOT NULL, priority INTEGER NOT NULL, samesite INTEGER NOT NULL, source_scheme INTEGER NOT NULL, source_port INTEGER NOT NULL, last_update_utc INTEGER NOT NULL, source_type INTEGER NOT NULL, has_cross_site_ancestor INTEGER NOT NULL)",
        &[],
    )
    .unwrap();
    for (host, name, value, days) in rows {
        let at = (lite_sync::now() as i64 + 11_644_473_600_000 + days * 86_400_000) * 1000;
        db.execute(
            "INSERT INTO cookies VALUES (1, ?1, '', ?2, ?3, x'', '/', ?4, 1, 1, 1, 1, 1, 1, 1, 2, 443, 1, 0, 0)",
            &[Value::text(host.to_string()), Value::text(name.to_string()), Value::text(value.to_string()), Value::Int(at)],
        )
        .unwrap();
    }
    db
}

fn jar_of(db: &Db) -> Vec<String> {
    let mut v: Vec<String> = db
        .query("SELECT host_key || ' ' || name || '=' || value FROM cookies", &[])
        .unwrap()
        .into_iter()
        .filter_map(|r| match r.into_iter().next() {
            Some(Value::Text(t)) => Some(t),
            _ => None,
        })
        .collect();
    v.sort();
    v
}

/// Every file of a computer but the browser's own, one after the other.
fn everything_beside_the_browser(p: &Pc) -> String {
    let (mut dirs, mut out) = (vec![p.dir.path().to_path_buf()], String::new());
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            if e.file_name() == "browser" {
                continue;
            }
            match e.file_type().unwrap().is_dir() {
                true => dirs.push(e.path()),
                false => out += &String::from_utf8_lossy(&std::fs::read(e.path()).unwrap_or_default()),
            }
        }
    }
    out
}

#[test]
fn sign_ins_are_handed_over_once_when_both_said_yes() {
    test(async {
        let (a, b) = (Pc::new("A", None), Pc::new("B", None));
        let da = cookies(&a, &[(".one.example", "sid", "SECRET-1", 30), (".one.example", "now", "SECRET-3", 0), (".one.example", "old", "SECRET-0", -1), ("www.two.example", "sid", "SECRET-2", 30)]);
        let db = cookies(&b, &[(".one.example", "sid", "mine", 30), (".three.example", "sid", "stays", 30)]);
        a.browser.set(true);
        std::fs::create_dir_all(a.dir.path().join("run")).unwrap();
        std::fs::write(a.dir.path().join("run/lite-browser.sock"), "").unwrap();
        // One that lasts until the browser is closed.
        da.execute("UPDATE cookies SET is_persistent = 0, has_expires = 0, creation_utc = expires_utc + 60000000, expires_utc = 0 WHERE name = 'now'", &[]).unwrap();
        pair(&a, &b).await;
        // Nothing is chosen at first, and nobody asked for anything.
        a.say("hand-sites");
        a.until("the sites", |a| matches!(&a.status().hand, Hand::Sites { sites } if sites == &["one.example", "two.example"])).await;
        assert_eq!(b.status().hand, Hand::None);
        // The other one says no.
        let id = a.id_of("B");
        a.say(&format!("hand {id} one.example"));
        b.until("the offer", |b| matches!(&b.status().hand, Hand::Ask { from, sites, count: 2, said: false, .. } if from == "A" && sites == &["one.example"])).await;
        b.say("hand-no");
        a.until("the no", |a| a.status().hand == Hand::Failed { why: HandTrouble::Refused }).await;
        assert_eq!(jar_of(&db), [".one.example sid=mine", ".three.example sid=stays"]);
        // Yes, but its browser runs: it waits, and has nothing yet.
        b.browser.set(true);
        a.say(&format!("hand {id} one.example"));
        b.until("the offer", |b| matches!(b.status().hand, Hand::Ask { said: false, .. })).await;
        b.say("hand-yes");
        b.until("waits", |b| matches!(b.status().hand, Hand::Ask { said: true, open: true, .. })).await;
        assert!(!everything_beside_the_browser(&b).contains("SECRET"));
        b.browser.set(false);
        a.until("sent", |a| a.status().hand == Hand::Sent { to: "B".into(), count: 2 }).await;
        b.until("taken", |b| b.status().hand == Hand::Taken { from: "A".into(), count: 2 }).await;
        // The site chosen, whole; not the other one, not the one that ended.
        assert_eq!(jar_of(&db), [".one.example sid=SECRET-1", ".three.example sid=stays"]);
        let at = b.dir.path().join("run").join(lite_sync_core::jar::IN);
        let given = std::fs::read_to_string(&at).unwrap();
        assert!(given.contains("SECRET-3") && !given.contains("SECRET-1"));
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&at).unwrap().permissions()) & 0o777, 0o600);
        // The browser takes that one and deletes it; then nothing is left anywhere.
        std::fs::remove_file(at).unwrap();
        for p in [&a, &b] {
            p.say("hand-stop");
            p.until("over", |p| p.status().hand == Hand::None).await;
            assert!(!everything_beside_the_browser(p).contains("SECRET"), "{}", p.name);
        }
    });
}

#[test]
fn sign_ins_do_not_go_through_a_relay() {
    test(async {
        let (_map, url, _server) = iroh::test_utils::run_relay_server().await.unwrap();
        let (a, b) = (Pc::new("A", Some(url.as_str())), Pc::new("B", Some(url.as_str())));
        let _da = cookies(&a, &[(".one.example", "sid", "SECRET-1", 30)]);
        pair(&a, &b).await;
        a.say(&format!("hand {} one.example", a.id_of("B")));
        a.until("no way", |a| a.status().hand == Hand::Failed { why: HandTrouble::Relayed }).await;
        assert!(!matches!(b.status().hand, Hand::Ask { .. }));
    });
}

// ---------- AI ----------

#[test]
fn the_keys_of_ai_services_go_only_with_their_own_switch() {
    test(async {
        let (a, b) = (Pc::new("A", None), Pc::new("B", None));
        pair(&a, &b).await;
        for p in [&a, &b] {
            p.say("item ai 1");
        }
        a.put("ai.json", r#"{"name":"Ada","profiles":[{"id":"p1","name":"Mine","provider":"openai","base_url":"https://api.example.org/v1","api_key":"SECRET","model":"m"},{"id":"p2","name":"Here","provider":"openai","base_url":"http://127.0.0.1:8080/v1","model":"m"}]}"#);
        b.until("a profile", |b| b.text("ai.json").contains("api.example.org")).await;
        sleep(Duration::from_secs(1)).await;
        assert!(!b.text("ai.json").contains("SECRET") && !b.text("ai.json").contains("127.0.0.1"), "{}", b.text("ai.json"));
        a.say("item ai-keys 1");
        sleep(Duration::from_secs(1)).await;
        assert!(!b.text("ai.json").contains("SECRET"));
        b.say("item ai-keys 1");
        b.until("the keys", |b| b.text("ai.json").contains("SECRET")).await;
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(b.file("ai.json")).unwrap().permissions()) & 0o777, 0o600);
        // The page's state never has one.
        let _: BTreeMap<String, serde_json::Value> = serde_json::from_str(&std::fs::read_to_string(b.dir.path().join("run/sync.json")).unwrap()).unwrap();
        assert!(!std::fs::read_to_string(b.dir.path().join("run/sync.json")).unwrap().contains("SECRET"));
    });
}
