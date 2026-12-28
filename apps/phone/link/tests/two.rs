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
    let (tx, rx) = channel();
    let way = Way { loopback: true, quiet, ..Way::default() };
    let e = Engine::start(dir.join(name).join("phone.json"), dir.join(name).join("in"), name.into(), way, move |n| drop(tx.send(n)));
    let s = Side { e, rx };
    s.until(|n| matches!(n, News::Devices { .. }).then_some(()));
    s
}

impl Side {
    fn until<T>(&self, f: impl Fn(&News) -> Option<T>) -> T {
        loop {
            let n = self.rx.recv_timeout(Duration::from_secs(40)).expect("news");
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
        phone.e.ask(Ask::Send { to: the_pc, name: "../photo.jpg".into(), source: Source::Path(src.clone()) });
        assert_eq!(phone.sent(), Ok(()));
        let (from, path) = pc.until(|n| if let News::Got { from, path, .. } = n { Some((*from, path.clone())) } else { None });
        assert_eq!((from, path.file_name().unwrap().to_str().unwrap()), (the_phone, turn));
        assert!(std::fs::read(path).unwrap() == big);
    }
    std::fs::write(&src, b"").unwrap();
    pc.e.ask(Ask::Send { to: the_phone, name: "empty".into(), source: Source::Path(src.clone()) });
    assert_eq!(pc.sent(), Ok(()));
    pc.e.ask(Ask::Send { to: the_phone, name: "x".into(), source: Source::Path(d.path().join("none")) });
    assert_eq!(pc.sent(), Err(Failure::Unread));
    // Nothing half way is left behind.
    assert_eq!(std::fs::read_dir(d.path().join("pc/in")).unwrap().count(), 2);

    // The key is in a file only its owner reads, and the pair outlives the program.
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(d.path().join("pc/phone.json")).unwrap().permissions().mode() & 0o777, 0o600);
    drop(phone);
    std::thread::sleep(Duration::from_millis(500));
    let phone = side(d.path(), "phone");
    phone.e.ask(Ask::Send { to: the_pc, name: "again".into(), source: Source::Path(src.clone()) });
    assert_eq!(phone.sent(), Ok(()));

    pc.e.ask(Ask::Forget { id: the_phone });
    pc.until(|n| matches!(n, News::Devices { devices, .. } if devices.is_empty()).then_some(()));
    phone.e.ask(Ask::Send { to: the_pc, name: "no".into(), source: Source::Path(src) });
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
        s.e.ask(Ask::Send { to, name: "a.txt".into(), source: Source::Path(src.clone()) });
        assert_eq!(s.sent(), Ok(()));
    }
}
