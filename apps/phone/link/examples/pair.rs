//! Two devices paired ahead, for a trial: `pair DIR COMPUTER PHONE` writes
//! `DIR/pc/phone.json` and `DIR/phone/phone.json`, by the same pairing two persons do.

use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

use lite_phone_link::{Ask, Engine, News};
use lite_sync_net::net::Way;

fn until<T>(rx: &Receiver<News>, f: impl Fn(News) -> Option<T>) -> T {
    loop {
        match rx.recv_timeout(Duration::from_secs(30)).expect("news") {
            News::Unpaired { why } => panic!("{why:?}"),
            n => {
                if let Some(t) = f(n) {
                    return t;
                }
            }
        }
    }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let [dir, pc, phone] = &a[..] else { panic!("pair DIR COMPUTER PHONE") };
    let start = |at: &str, name: &str| {
        let d = PathBuf::from(dir).join(at);
        assert!(!d.join("phone.json").exists(), "{at} is paired already");
        std::fs::create_dir_all(&d).unwrap();
        let (tx, rx) = channel();
        let e = Engine::start(d.join("phone.json"), d.join("in"), name.into(), Way { loopback: true, ..Way::default() }, move |n| drop(tx.send(n)));
        until(&rx, |n| matches!(n, News::Devices { .. }).then_some(()));
        (e, rx)
    };
    let (pc, phone) = (start("pc", pc), start("phone", phone));
    pc.0.ask(Ask::Show);
    let link = until(&pc.1, |n| if let News::Code { link, .. } = n { Some(link) } else { None });
    phone.0.ask(Ask::Join { link });
    let number = |rx| until(rx, |n| if let News::Question { number, .. } = n { Some(number) } else { None });
    assert_eq!(number(&pc.1), number(&phone.1));
    for s in [&pc, &phone] {
        s.0.ask(Ask::Answer { yes: true });
    }
    for s in [&pc, &phone] {
        until(&s.1, |n| matches!(n, News::Paired { .. }).then_some(()));
    }
}
