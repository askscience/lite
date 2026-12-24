//! The server with whole computers around it, in one process and on 127.0.0.1 only. What
//! it may keep, and what it can do with it, is tested where that is decided
//! (lite-sync-core's `depot`, `group` and `pair`); here is that the programs do it.

#[path = "../../sync/tests/common/mod.rs"]
mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use common::*;
use lite_sync::net::{self, Way};
use lite_sync_core::crypto::random;
use lite_sync_core::id::Id;
use lite_sync_core::status::{Pairing, Restore, State};
use lite_sync_net::shop::STORE;
use lite_sync_server::config::Config;
use lite_sync_server::{Options, Status, Tell};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::UnixStream;
use tokio::sync::oneshot;
use tokio::time::{sleep, timeout, Instant};

struct Attic {
    dir: tempfile::TempDir,
    port: u16,
    limit: u64,
    /// A thread of its own, so that nothing is left of it when it stops, as of a program.
    run: Option<(oneshot::Sender<()>, std::thread::JoinHandle<()>)>,
}

struct Line {
    said: Lines<BufReader<OwnedReadHalf>>,
    tx: OwnedWriteHalf,
}

impl Line {
    async fn next(&mut self) -> Tell {
        let l = timeout(Duration::from_secs(45), self.said.next_line()).await.expect("an answer").unwrap().expect("a line");
        serde_json::from_str(&l).unwrap()
    }
}

impl Attic {
    fn new(limit: u64) -> Attic {
        // A port of its own: the tests run side by side.
        let port = std::net::UdpSocket::bind("0.0.0.0:0").unwrap().local_addr().unwrap().port();
        let mut a = Attic { dir: tempfile::tempdir().unwrap(), port, limit, run: None };
        a.start();
        a
    }

    fn data(&self) -> PathBuf {
        self.dir.path().join("data")
    }

    fn start(&mut self) {
        let config = Config { name: "Attic".into(), port: self.port, limit: self.limit, ..Config::default() };
        let o = Options { config, data: self.data(), socket: self.dir.path().join("run/control.sock"), loopback: true };
        let (stop, stopped) = oneshot::channel::<()>();
        let t = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            tokio::task::LocalSet::new().block_on(&rt, async {
                tokio::select! {
                    done = lite_sync_server::run(o) => done.unwrap(),
                    _ = stopped => {}
                }
            });
        });
        self.run = Some((stop, t));
    }

    async fn stop(&mut self) {
        let (stop, t) = self.run.take().unwrap();
        drop(stop);
        tokio::task::spawn_blocking(move || t.join()).await.unwrap().unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        while self.on_the_network() {
            assert!(Instant::now() < end, "its port is still taken");
            sleep(Duration::from_millis(50)).await;
        }
    }

    async fn ask(&self, cmd: &str) -> Line {
        let at = self.dir.path().join("run/control.sock");
        let end = Instant::now() + Duration::from_secs(10);
        let c = loop {
            match UnixStream::connect(&at).await {
                Ok(c) => break c,
                Err(e) => assert!(Instant::now() < end, "{e}"),
            }
            sleep(Duration::from_millis(20)).await;
        };
        let (rx, mut tx) = c.into_split();
        tx.write_all(format!("{cmd}\n").as_bytes()).await.unwrap();
        Line { said: BufReader::new(rx).lines(), tx }
    }

    async fn status(&self) -> Status {
        match self.ask("status").await.next().await {
            Tell::Status(s) => s,
            t => panic!("{t:?}"),
        }
    }

    /// The port is open: somebody was paired.
    fn on_the_network(&self) -> bool {
        std::net::UdpSocket::bind(("0.0.0.0", self.port)).is_err()
    }

    /// It says goodbye first.
    async fn leaves_the_network(&self) {
        for _ in 0..100 {
            if !self.on_the_network() {
                return;
            }
            sleep(Duration::from_millis(100)).await;
        }
        panic!("still on the network");
    }

    /// Paired with `p`, both looking at the number.
    async fn hire(&self, p: &Pc) {
        let mut line = self.ask("pair").await;
        let Tell::Code { code, link, .. } = line.next().await else { panic!() };
        assert!(link.contains('?'), "{link}");
        p.say(&format!("join {}", if p.quiet { link } else { code }));
        let Tell::Ask { name, number } = line.next().await else { panic!() };
        assert_eq!(name, p.name);
        p.until("the number", |p| matches!(p.status().pairing, Pairing::Compare { .. })).await;
        // The same number on both sides, and the page is told that this is a server.
        assert_eq!(p.status().pairing, Pairing::Compare { name: "Attic".into(), number, said: false, server: true });
        p.say("yes");
        sleep(Duration::from_millis(200)).await;
        assert!(p.status().servers.is_empty(), "one yes is not enough");
        line.tx.write_all(b"yes\n").await.unwrap();
        assert_eq!(line.next().await, Tell::Done { name: p.name.into() });
        p.until("paired", |p| p.status().servers.iter().any(|s| s.name == "Attic" && s.state == State::Synced)).await;
    }

    /// Every byte it has on its disk.
    fn all(&self) -> Vec<u8> {
        fn of(dir: &Path, out: &mut Vec<u8>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                match e.file_type().unwrap().is_dir() {
                    true => of(&e.path(), out),
                    false => out.extend(std::fs::read(e.path()).unwrap()),
                }
            }
        }
        let mut out = Vec::new();
        of(&self.data(), &mut out);
        out
    }

    /// Until it works for `n`.
    async fn works_for(&self, n: usize) {
        let end = Instant::now() + Duration::from_secs(30);
        while self.status().await.computers != n {
            assert!(Instant::now() < end, "not {n}: {:?}", self.status().await);
            sleep(Duration::from_millis(100)).await;
        }
    }

    fn has(&self, what: &str) -> bool {
        self.all().windows(what.len()).any(|w| w == what.as_bytes())
    }
}

const ROOM: u64 = 64 << 20;

/// A computer that shares its settings.
fn sharing(name: &'static str) -> Pc {
    let p = Pc::new(name, None);
    p.say("item settings 1");
    p
}

#[test]
fn a_change_reaches_a_computer_that_was_off_through_the_server() {
    test(async {
        let (mut a, mut b, s) = (sharing("A"), sharing("B"), Attic::new(ROOM));
        assert_eq!(s.status().await.computers, 0);
        assert!(!s.on_the_network(), "not paired, not on the network");
        pair(&a, &b).await;
        s.hire(&a).await;
        // The other one hears of the server from the first.
        b.until("the server", |b| b.status().servers.iter().any(|s| s.name == "Attic" && s.state == State::Synced)).await;
        // It is no computer: neither page shows it as one.
        assert!(a.status().computers.len() == 1 && b.status().computers.len() == 1);
        b.stop().await;
        a.put("settings.conf", "gap=7\ndock=0\n");
        sleep(Duration::from_secs(2)).await;
        a.until("given to the server", |a| a.status().servers[0].state == State::Synced).await;
        a.stop().await;
        // The two are never on together from here.
        b.start();
        b.until("the change", |b| b.text("settings.conf").contains("gap=7")).await;
        let st = s.status().await;
        assert!(st.computers == 2 && st.documents > 0 && st.used > 0 && st.used <= st.limit, "{st:?}");
        // What it has says nothing: not a setting, not the name of a computer's theme.
        assert!(!s.has("gap=7") && !s.has("dock"));
    });
}

#[test]
fn a_server_is_found_where_no_call_gets_through() {
    test(async {
        let (a, mut s) = (Pc::on("A", None, true), Attic::new(ROOM));
        a.say("item settings 1");
        a.put("settings.conf", "gap=4\n");
        s.hire(&a).await;
        a.say("paper");
        a.until("a code", |a| !a.status().paper.code.is_empty()).await;
        let code = a.status().paper.code;
        s.works_for(2).await;
        // The same with the line that `status` prints.
        let (id, port) = (s.status().await.id, s.port);
        let c = Pc::on("C", None, true);
        c.say("item settings 1");
        c.say(&format!("recover {code} lite-sync-server:{id}?127.0.0.1:{port}"));
        c.until("the settings", |c| c.text("settings.conf").contains("gap=4") && c.status().servers.iter().any(|s| s.state == State::Synced)).await;
        s.stop().await;
    });
}

#[test]
fn after_a_new_start_it_goes_on() {
    test(async {
        let (a, mut s) = (sharing("A"), Attic::new(ROOM));
        s.hire(&a).await;
        s.stop().await;
        s.start();
        a.put("settings.conf", "gap=9\n");
        a.say("now");
        let before = a.status().servers[0].last;
        a.until("met again", |a| a.status().servers[0].last > before && a.status().servers[0].state == State::Synced).await;
        assert_eq!(s.status().await.computers, 1);
        // Files for its own user only.
        let mode = |p: &Path| std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(p).unwrap().permissions()) & 0o777;
        assert_eq!(mode(&s.data()), 0o700);
        let mut dirs = vec![s.data()];
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                match e.file_type().unwrap().is_dir() {
                    true => dirs.push(e.path()),
                    false => assert_eq!(mode(&e.path()), 0o600, "{:?}", e.path()),
                }
            }
        }
    });
}

#[test]
fn a_stranger_gets_nothing_from_a_server() {
    test(async {
        let (a, s) = (sharing("A"), Attic::new(ROOM));
        s.hire(&a).await;
        let id: Id = s.status().await.id.parse().unwrap();
        let way = Way { loopback: true, ..Way::default() };
        let ep = net::bind(&random(), 0, &[], &way, None).await.unwrap();
        let at = std::net::SocketAddr::from(([127, 0, 0, 1], s.port));
        let to = net::route(&ep, &way, &id, &[at], "").unwrap();
        // The gate closes the door before a word was said, for each of its protocols.
        for alpn in [STORE, net::SYNC, net::PAIR] {
            let done = timeout(Duration::from_secs(10), async {
                let c = ep.connect(to.clone(), alpn).await.ok()?;
                let (mut tx, mut rx) = c.open_bi().await.ok()?;
                tx.write_all(b"\x00\x00\x00\x01x").await.ok()?;
                rx.read_to_end(1024).await.ok().filter(|b| !b.is_empty())
            })
            .await;
            assert_eq!(done.unwrap_or(None), None);
        }
        ep.close().await;
        assert_eq!(s.status().await.computers, 1);
    });
}

#[test]
fn a_no_at_either_side_pairs_nobody() {
    test(async {
        let (a, s) = (sharing("A"), Attic::new(ROOM));
        for no_here in [true, false] {
            let mut line = s.ask("pair").await;
            let Tell::Code { code, .. } = line.next().await else { panic!() };
            a.say(&format!("join {code}"));
            let Tell::Ask { .. } = line.next().await else { panic!() };
            a.until("the number", |a| matches!(a.status().pairing, Pairing::Compare { .. })).await;
            if no_here {
                line.tx.write_all(b"no\n").await.unwrap();
                a.say("yes");
            } else {
                line.tx.write_all(b"yes\n").await.unwrap();
                a.say("no");
            }
            assert!(matches!(line.next().await, Tell::Failed { .. }));
            sleep(Duration::from_secs(1)).await;
            assert!(a.status().servers.is_empty() && s.status().await.computers == 0);
            a.say("pair-stop");
        }
        a.until("off the network", |a| !a.on_the_network()).await;
        s.leaves_the_network().await;
    });
}

#[test]
fn a_removed_server_forgets_everything() {
    test(async {
        let (a, b, s) = (sharing("A"), sharing("B"), Attic::new(ROOM));
        pair(&a, &b).await;
        s.hire(&a).await;
        let id = a.status().servers[0].id.clone();
        a.say(&format!("remove {id}"));
        for p in [&a, &b] {
            p.until("no server", |p| p.status().servers.is_empty()).await;
        }
        s.works_for(0).await;
        let st = s.status().await;
        assert_eq!((st.documents, st.copies, st.used), (0, 0, 0));
        s.leaves_the_network().await;
        // The two go on as before, and the server can be taken on again.
        assert!(a.status().computers.len() == 1 && b.status().computers.len() == 1);
        s.hire(&b).await;
        assert_ne!(s.status().await.id, id, "a new identity: the old one is out for good");
    });
}

#[test]
fn a_server_that_leaves_is_gone_from_the_page() {
    test(async {
        let (a, s) = (sharing("A"), Attic::new(ROOM));
        s.hire(&a).await;
        assert_eq!(s.ask("remove").await.next().await, Tell::Removed);
        let st = s.status().await;
        assert!(st.computers == 0 && st.leaving && s.on_the_network());
        a.say("now");
        a.until("no server", |a| a.status().servers.is_empty()).await;
        s.leaves_the_network().await;
        assert!(!s.status().await.leaving);
    });
}

#[test]
fn a_removed_computer_gets_nothing_more() {
    test(async {
        let (a, mut b, s) = (sharing("A"), sharing("B"), Attic::new(ROOM));
        pair(&a, &b).await;
        s.hire(&a).await;
        b.until("the server", |b| b.status().servers.iter().any(|s| s.state == State::Synced)).await;
        let id = a.id_of("B");
        b.stop().await;
        a.say(&format!("remove {id}"));
        a.until("alone", |a| a.status().computers.is_empty()).await;
        a.put("settings.conf", "gap=8\n");
        a.until("given to the server", |a| a.status().servers[0].state == State::Synced).await;
        s.works_for(1).await;
        // The server tells it, in the group's own words; it starts anew.
        b.start();
        b.until("told", |b| b.status().servers.is_empty() && b.status().computers.is_empty()).await;
        assert!(!b.text("settings.conf").contains("gap=8"));
        assert_eq!(s.status().await.computers, 1);
    });
}

#[test]
fn a_full_server_says_so() {
    test(async {
        let (a, s) = (sharing("A"), Attic::new(4096));
        s.hire(&a).await;
        a.say("item themes 1");
        for i in 0..40 {
            std::fs::write(a.file("themes").join(format!("t{i}.json")), format!(r##"{{"name":"Theme {i}","palette":{{"accent":"#{i:06x}"}}}}"##)).unwrap();
        }
        a.until("full", |a| a.status().servers[0].full).await;
        let st = s.status().await;
        assert!(st.used <= 4096, "{st:?}");
    });
}

#[test]
fn a_recovery_code_brings_the_group_back_when_all_computers_are_lost() {
    test(async {
        let (mut a, s) = (sharing("A"), Attic::new(ROOM));
        s.hire(&a).await;
        a.put("settings.conf", "gap=6\n");
        sleep(Duration::from_secs(2)).await;
        a.say("paper");
        a.until("a code", |a| !a.status().paper.code.is_empty()).await;
        let code = a.status().paper.code;
        a.say("paper-seen");
        a.until("shown once", |a| a.status().paper.code.is_empty() && a.status().paper.made > 0).await;
        // The server has the new key's envelope for the code, and never the code.
        s.works_for(2).await;
        a.until("everything given", |a| a.status().servers[0].state == State::Synced).await;
        assert!(!s.has(&code) && !s.has(&code.replace('-', "")));
        a.stop().await;
        drop(a);

        let c = sharing("C");
        // One letter wrong: known at once, nobody is asked.
        let mut wrong = code.clone().into_bytes();
        wrong[0] = if wrong[0] == b'7' { b'8' } else { b'7' };
        c.say(&format!("recover {}", String::from_utf8(wrong).unwrap()));
        c.until("a wrong code", |c| matches!(c.status().pairing, Pairing::Failed { .. })).await;
        c.say(&format!("recover {}", code.to_lowercase()));
        c.until("back", |c| c.status().pairing == Pairing::Recovered).await;
        c.until("the settings", |c| c.text("settings.conf").contains("gap=6")).await;
        c.until("its server", |c| c.status().servers.iter().any(|s| s.name == "Attic" && s.state == State::Synced)).await;
    });
}

#[test]
fn a_dropped_recovery_code_opens_nothing() {
    test(async {
        let (mut a, s) = (sharing("A"), Attic::new(ROOM));
        s.hire(&a).await;
        a.say("paper");
        a.until("a code", |a| !a.status().paper.code.is_empty()).await;
        let code = a.status().paper.code;
        s.works_for(2).await;
        a.say("paper-drop");
        a.until("none", |a| a.status().paper.made == 0).await;
        s.works_for(1).await;
        a.stop().await;
        let c = sharing("C");
        c.say(&format!("recover {code}"));
        c.until("nothing", |c| matches!(c.status().pairing, Pairing::Failed { .. })).await;
        assert!(c.status().servers.is_empty() && !c.text("settings.conf").contains("gap"));
    });
}

#[test]
fn what_the_server_had_that_day_comes_back() {
    test(async {
        let (a, s) = (sharing("A"), Attic::new(ROOM));
        a.put("settings.conf", "gap=5\n");
        s.hire(&a).await;
        a.say("restore settings 2020-01-01");
        a.until("nothing of that day", |a| a.status().restore == Restore::Nothing).await;
        a.say("restore settings 2999-01-01");
        a.until("an answer", |a| matches!(a.status().restore, Restore::Done | Restore::Nothing)).await;
        assert!(a.text("settings.conf").contains("gap=5"));
    });
}
