//! Two engines on this machine: a computer that shows a code and a phone that reads it.

use std::path::Path;
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

use lite_phone_link::{Ask, Engine, Failure, News, Source};
use lite_sync_core::id::Id;
use lite_sync_core::status::Trouble;
use lite_sync_net::net::Way;

struct Side {
    e: Engine,
    rx: Receiver<News>,
}

fn side(dir: &Path, name: &str) -> Side {
    on(dir, name, false)
}

fn on(dir: &Path, name: &str, quiet: bool) -> Side {
    with(dir, name, Way { loopback: true, quiet, ..Way::default() })
}

fn with(dir: &Path, name: &str, way: Way) -> Side {
    let (tx, rx) = channel();
    let e = Engine::start(dir.join(name).join("phone.json"), dir.join(name).join("in"), name.into(), way, move |n| drop(tx.send(n)));
    let s = Side { e, rx };
    s.until(|n| matches!(n, News::Devices { .. }).then_some(()));
    s
}

impl Side {
    fn until<T>(&self, f: impl Fn(&News) -> Option<T>) -> T {
        let end = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            let n = self.rx.recv_timeout(end.saturating_duration_since(std::time::Instant::now())).expect("news");
            if std::env::var_os("SHOW").is_some() {
                eprintln!("{:.120}", format!("{n:?}"));
            }
            if let Some(t) = f(&n) {
                return t;
            }
        }
    }

    fn link(&self) -> String {
        self.e.ask(Ask::Show);
        self.until(|n| if let News::Code { link, .. } = n { Some(link.clone()) } else { None })
    }

    fn number(&self) -> String {
        self.until(|n| if let News::Question { number, .. } = n { Some(number.clone()) } else { None })
    }

    fn paired(&self) -> Id {
        self.until(|n| match n {
            News::Paired { id, .. } => Some(*id),
            News::Unpaired { why } => panic!("{why:?}"),
            _ => None,
        })
    }

    fn sent(&self) -> Result<(), Failure> {
        self.until(|n| match n {
            News::Sent { .. } => Some(Ok(())),
            News::Unsent { why, .. } => Some(Err(*why)),
            _ => None,
        })
    }
}

fn pair(pc: &Side, phone: &Side) -> (Id, Id) {
    let link = pc.link();
    assert!(link.starts_with("lite-phone:"));
    phone.e.ask(Ask::Join { link });
    assert_eq!(pc.number(), phone.number());
    pc.e.ask(Ask::Answer { yes: true });
    phone.e.ask(Ask::Answer { yes: true });
    (pc.paired(), phone.paired())
}

#[test]
fn a_pair_sends_files_both_ways_and_stops_when_forgotten() {
    let d = tempfile::tempdir().unwrap();
    let (pc, phone) = (side(d.path(), "pc"), side(d.path(), "phone"));
    let (the_phone, the_pc) = pair(&pc, &phone);

    let big: Vec<u8> = (0..5_000_000u32).map(|i| (i * 7 / 3) as u8).collect();
    let src = d.path().join("photo.jpg");
    std::fs::write(&src, &big).unwrap();
    for turn in ["photo.jpg", "photo (2).jpg"] {
        phone.e.ask(Ask::Send { to: the_pc, name: "../photo.jpg".into(), source: Source::Path(src.clone()), tag: 0 });
        assert_eq!(phone.sent(), Ok(()));
        let (from, path) = pc.until(|n| if let News::Got { from, path, .. } = n { Some((*from, path.clone())) } else { None });
        assert_eq!((from, path.file_name().unwrap().to_str().unwrap()), (the_phone, turn));
        assert!(std::fs::read(path).unwrap() == big);
    }
    std::fs::write(&src, b"").unwrap();
    pc.e.ask(Ask::Send { to: the_phone, name: "empty".into(), source: Source::Path(src.clone()), tag: 0 });
    assert_eq!(pc.sent(), Ok(()));
    pc.e.ask(Ask::Send { to: the_phone, name: "x".into(), source: Source::Path(d.path().join("none")), tag: 0 });
    assert_eq!(pc.sent(), Err(Failure::Unread));
    // Nothing half way is left behind.
    assert_eq!(std::fs::read_dir(d.path().join("pc/in")).unwrap().count(), 2);

    // The key is in a file only its owner reads, and the pair outlives the program.
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(d.path().join("pc/phone.json")).unwrap().permissions().mode() & 0o777, 0o600);
    drop(phone);
    std::thread::sleep(Duration::from_millis(500));
    let phone = side(d.path(), "phone");
    phone.e.ask(Ask::Send { to: the_pc, name: "again".into(), source: Source::Path(src.clone()), tag: 0 });
    assert_eq!(phone.sent(), Ok(()));

    pc.e.ask(Ask::Forget { id: the_phone });
    pc.until(|n| matches!(n, News::Devices { devices, .. } if devices.is_empty()).then_some(()));
    phone.e.ask(Ask::Send { to: the_pc, name: "no".into(), source: Source::Path(src), tag: 0 });
    assert!(phone.sent().is_err());
}

#[test]
fn a_no_ends_it_for_both() {
    let d = tempfile::tempdir().unwrap();
    let (pc, phone) = (side(d.path(), "pc"), side(d.path(), "phone"));
    phone.e.ask(Ask::Join { link: "https://example.org".into() });
    let why = |s: &Side| s.until(|n| if let News::Unpaired { why } = n { Some(*why) } else { None });
    assert_eq!(why(&phone), Trouble::Code);
    phone.e.ask(Ask::Join { link: pc.link() });
    assert_eq!(pc.number(), phone.number());
    phone.e.ask(Ask::Answer { yes: true });
    pc.e.ask(Ask::Answer { yes: false });
    assert_eq!((why(&pc), why(&phone)), (Trouble::Refused, Trouble::Refused));
}

#[test]
fn they_find_each_other_where_no_call_gets_through() {
    let d = tempfile::tempdir().unwrap();
    let (pc, phone) = (on(d.path(), "pc", true), on(d.path(), "phone", true));
    let (the_phone, the_pc) = pair(&pc, &phone);
    let src = d.path().join("a.txt");
    std::fs::write(&src, b"hello").unwrap();
    for (s, to) in [(&pc, the_phone), (&phone, the_pc)] {
        s.e.ask(Ask::Send { to, name: "a.txt".into(), source: Source::Path(src.clone()), tag: 0 });
        assert_eq!(s.sent(), Ok(()));
    }
}

#[test]
fn they_talk_and_the_talk_comes_back() {
    let d = tempfile::tempdir().unwrap();
    let (pc, phone) = (side(d.path(), "pc"), side(d.path(), "phone"));
    let (the_phone, the_pc) = pair(&pc, &phone);
    let heard = |s: &Side| s.until(|n| if let News::Said { what, .. } = n { Some(what["n"].as_u64().unwrap()) } else { None });
    let open = |s: &Side| s.until(|n| matches!(n, News::Talking { .. }).then_some(()));
    phone.e.ask(Ask::Talk { to: the_pc });
    open(&pc);
    open(&phone);
    for n in 0..200u64 {
        pc.e.ask(Ask::Say { to: the_phone, what: serde_json::json!({ "n": n, "pad": "x".repeat(5000) }) });
        phone.e.ask(Ask::Say { to: the_pc, what: serde_json::json!({ "n": n }) });
    }
    for n in 0..200 {
        assert_eq!((heard(&pc), heard(&phone)), (n, n));
    }
    // The computer starts again: the phone finds it by itself.
    drop(pc);
    phone.until(|n| matches!(n, News::Silent { .. }).then_some(()));
    let pc = side(d.path(), "pc");
    open(&pc);
    phone.until(|n| matches!(n, News::Talking { .. }).then_some(()));
    // Hushed, it stays quiet; forgotten, it ends.
    phone.e.ask(Ask::Hush);
    pc.until(|n| matches!(n, News::Silent { .. }).then_some(()));
    phone.e.ask(Ask::Talk { to: the_pc });
    open(&pc);
    pc.e.ask(Ask::Forget { id: the_phone });
    phone.until(|n| matches!(n, News::Silent { why: Failure::Forgotten, .. }).then_some(()));
}

#[test]
fn a_relay_carries_it_when_there_is_no_other_way() {
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let (_map, url, _server) = rt.block_on(iroh::test_utils::run_relay_server()).unwrap();
    let way = || Way {
        net: lite_sync_core::config::Net::Own,
        relay: url.to_string(),
        certificates: Some(iroh::tls::CaTlsConfig::insecure_skip_verify()),
        relay_only: true,
        quiet: true,
        ..Way::default()
    };
    through_it(way, 3_000_000);
}

/// By hand (`--ignored`): it needs the internet. (They are slow on purpose: words go
/// through well, a big file takes minutes.)
#[test]
#[ignore]
fn the_public_relays_carry_it() {
    through_it(|| Way { relay_only: true, quiet: true, ..lite_phone_link::way() }, 300_000);
}

fn through_it(way: impl Fn() -> Way, size: usize) {
    let d = tempfile::tempdir().unwrap();
    let (pc, phone) = (with(d.path(), "pc", way()), with(d.path(), "phone", way()));
    let (the_phone, the_pc) = pair(&pc, &phone);
    phone.e.ask(Ask::Talk { to: the_pc });
    pc.until(|n| matches!(n, News::Talking { .. }).then_some(()));
    phone.until(|n| matches!(n, News::Talking { .. }).then_some(()));
    phone.e.ask(Ask::Moved);
    pc.e.ask(Ask::Say { to: the_phone, what: serde_json::json!("hello") });
    phone.until(|n| matches!(n, News::Said { what, .. } if what == "hello").then_some(()));
    let big = d.path().join("big");
    std::fs::write(&big, vec![7; size]).unwrap();
    phone.e.ask(Ask::Send { to: the_pc, name: "big".into(), source: Source::Path(big), tag: 0 });
    let got = pc.until(|n| if let News::Got { path, .. } = n { Some(path.clone()) } else { None });
    assert_eq!(std::fs::metadata(got).unwrap().len(), size as u64);
    assert_eq!(phone.sent(), Ok(()));
}
