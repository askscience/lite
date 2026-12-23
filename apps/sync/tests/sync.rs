//! Whole services against each other, in one process and on 127.0.0.1 only: each with
//! its own folders, finding each other as they would on a local network, or through a
//! relay of the test's own. Nothing leaves the machine.

use std::cell::Cell;
use std::future::Future;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use lite_sync::net::{self, Way};
use lite_sync::service::{self, Options};
use lite_sync_core::config::{Config, Net};
use lite_sync_core::crypto::random;
use lite_sync_core::id::Id;
use lite_sync_core::status::{Pairing, State, Status, Trouble};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::{sleep, Instant};

struct Pc {
    dir: tempfile::TempDir,
    name: &'static str,
    relay: Option<String>,
    tx: Option<mpsc::UnboundedSender<String>>,
    run: Option<JoinHandle<()>>,
    /// How often the apps were told to read their settings again.
    told: Rc<Cell<u32>>,
}

impl Pc {
    fn new(name: &'static str, relay: Option<&str>) -> Pc {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("lite/themes")).unwrap();
        let cfg = Config { on: true, name: name.into(), net: if relay.is_some() { Net::Own } else { Net::Local }, relay: relay.unwrap_or_default().into(), ..Config::default() };
        std::fs::write(dir.path().join("lite/sync.json"), cfg.text()).unwrap();
        let mut p = Pc { dir, name, relay: relay.map(Into::into), tx: None, run: None, told: Rc::default() };
        p.start();
        p
    }

    fn start(&mut self) {
        let at = self.dir.path();
        let told = self.told.clone();
        let o = Options {
            config: at.join("lite"),
            data: at.join("data"),
            status: at.join("run/sync.json"),
            loopback: true,
            certificates: self.relay.as_ref().map(|_| iroh::tls::CaTlsConfig::insecure_skip_verify()),
            relay_only: self.relay.is_some(),
            minute: Duration::from_millis(400),
            changed: Box::new(move |t| {
                if t.settings {
                    told.set(told.get() + 1);
                }
            }),
            told: Box::new(|| {}),
        };
        let (tx, rx) = mpsc::unbounded_channel();
        let name = self.name;
        self.tx = Some(tx);
        self.run = Some(tokio::task::spawn_local(async move {
            if let Err(e) = service::run(o, rx).await {
                panic!("{name}: {e}");
            }
        }));
    }

    async fn stop(&mut self) {
        self.tx = None;
        self.run.take().unwrap().await.unwrap();
    }

    fn say(&self, m: &str) {
        self.tx.as_ref().unwrap().send(m.into()).unwrap();
    }

    fn status(&self) -> Status {
        std::fs::read_to_string(self.dir.path().join("run/sync.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    fn file(&self, f: &str) -> PathBuf {
        self.dir.path().join("lite").join(f)
    }

    fn put(&self, f: &str, t: &str) {
        let tmp = self.file("x.tmp");
        std::fs::write(&tmp, t).unwrap();
        std::fs::rename(tmp, self.file(f)).unwrap();
    }

    fn text(&self, f: &str) -> String {
        std::fs::read_to_string(self.file(f)).unwrap_or_default()
    }

    /// Waits for `f` to hold.
    async fn until(&self, what: &str, f: impl Fn(&Pc) -> bool) {
        let end = Instant::now() + Duration::from_secs(45);
        while !f(self) {
            assert!(Instant::now() < end, "{}: {what}: {:?}\n{}", self.name, self.status(), self.text("settings.conf"));
            sleep(Duration::from_millis(30)).await;
        }
    }

    /// Has it an endpoint for its group? Its port is taken then.
    fn on_the_network(&self) -> bool {
        let port = std::fs::read_to_string(self.dir.path().join("data/port")).ok().and_then(|p| p.parse::<u16>().ok());
        port.is_some_and(|p| std::net::UdpSocket::bind(("127.0.0.1", p)).is_err())
    }

    /// Nobody is paired, and the endpoint goes, at the latest when the time to say
    /// goodbye is over, and the three seconds QUIC waits for an answer to its last word.
    async fn alone(&self) {
        self.until("alone", |p| p.status().computers.is_empty()).await;
        let from = Instant::now();
        self.until("off the network", |p| !p.on_the_network()).await;
        assert!(from.elapsed() < net::FAREWELL + Duration::from_secs(5), "{}: {:?}", self.name, from.elapsed());
    }

    fn id_of(&self, name: &str) -> String {
        self.status().computers.iter().find(|c| c.name == name).map(|c| c.id.clone()).unwrap_or_default()
    }
}

fn test<F: Future<Output = ()>>(f: F) {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    tokio::task::LocalSet::new().block_on(&rt, f);
}

async fn code(a: &Pc) -> (String, String) {
    a.say("pair");
    a.until("a code", |a| matches!(a.status().pairing, Pairing::Code { link, .. } if link.contains('?') || a.relay.is_some())).await;
    let Pairing::Code { code, link, .. } = a.status().pairing else { unreachable!() };
    (code, link)
}

async fn compare(a: &Pc, b: &Pc) {
    for p in [a, b] {
        p.until("a number", |p| matches!(p.status().pairing, Pairing::Compare { .. })).await;
    }
    let (Pairing::Compare { name: na, number: a1, .. }, Pairing::Compare { name: nb, number: b1, .. }) = (a.status().pairing, b.status().pairing) else { unreachable!() };
    assert_eq!((na.as_str(), nb.as_str(), a1), (b.name, a.name, b1));
}

async fn pair(a: &Pc, b: &Pc) {
    let (code, _) = code(a).await;
    b.say(&format!("join {}", code.to_lowercase()));
    compare(a, b).await;
    a.say("yes");
    sleep(Duration::from_millis(200)).await;
    // One yes is not enough.
    assert!(a.status().computers.iter().all(|c| c.name != b.name));
    b.say("yes");
    for (p, o) in [(a, b), (b, a)] {
        p.until("paired", |p| matches!(p.status().pairing, Pairing::Done { .. })).await;
        p.until("the first exchange", |p| p.status().computers.iter().any(|c| c.name == o.name && c.state == State::Synced)).await;
    }
}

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
        let ep = net::bind(&random(), 0, None, &way, None).await.unwrap();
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
