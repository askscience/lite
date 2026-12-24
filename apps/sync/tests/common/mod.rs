//! A computer for the tests: a whole service with folders of its own, in this process and
//! on 127.0.0.1 only.
#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use lite_sync::net;
use lite_sync::service::{self, Options};
use lite_sync_core::config::{Config, Net};
use lite_sync_core::status::{Pairing, State, Status};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::{sleep, Instant};

pub struct Pc {
    pub dir: tempfile::TempDir,
    pub name: &'static str,
    pub relay: Option<String>,
    /// No call on the local network gets through.
    pub quiet: bool,
    tx: Option<mpsc::UnboundedSender<String>>,
    pub run: Option<JoinHandle<()>>,
    /// How often the apps were told to read their settings again.
    pub told: Rc<Cell<u32>>,
    /// The browser runs, and what it was told.
    pub browser: Rc<Cell<bool>>,
    pub said: Rc<RefCell<Vec<String>>>,
    /// The cookies the running browser has in no file (JSON).
    pub passing: Rc<RefCell<String>>,
}

impl Pc {
    pub fn new(name: &'static str, relay: Option<&str>) -> Pc {
        Pc::on(name, relay, false)
    }

    pub fn on(name: &'static str, relay: Option<&str>, quiet: bool) -> Pc {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("lite/themes")).unwrap();
        let cfg = Config { on: true, name: name.into(), net: if relay.is_some() { Net::Own } else { Net::Local }, relay: relay.unwrap_or_default().into(), ..Config::default() };
        std::fs::write(dir.path().join("lite/sync.json"), cfg.text()).unwrap();
        let mut p = Pc { dir, name, relay: relay.map(Into::into), quiet, tx: None, run: None, told: Rc::default(), browser: Rc::default(), said: Rc::default(), passing: Rc::new(RefCell::new("[]".into())) };
        p.start();
        p
    }

    pub fn start(&mut self) {
        let at = self.dir.path();
        let told = self.told.clone();
        let (runs, said, passing, run) = (self.browser.clone(), self.said.clone(), self.passing.clone(), at.join("run"));
        let o = Options {
            config: at.join("lite"),
            data: at.join("data"),
            browser: at.join("browser"),
            status: at.join("run/sync.json"),
            loopback: true,
            certificates: self.relay.as_ref().map(|_| iroh::tls::CaTlsConfig::insecure_skip_verify()),
            relay_only: self.relay.is_some(),
            quiet: self.quiet,
            minute: Duration::from_millis(400),
            changed: Box::new(move |t| {
                if t.settings {
                    told.set(told.get() + 1);
                }
            }),
            told: Box::new(|| {}),
            ask_browser: Rc::new(move |m| {
                if runs.get() {
                    said.borrow_mut().push(m.into());
                    if m == "cookies" {
                        std::fs::write(run.join(lite_sync_core::jar::OUT), passing.borrow().as_bytes()).unwrap();
                    }
                }
                runs.get()
            }),
            asked: Box::new(|| {}),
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

    pub async fn stop(&mut self) {
        self.tx = None;
        self.run.take().unwrap().await.unwrap();
    }

    pub fn say(&self, m: &str) {
        self.tx.as_ref().unwrap().send(m.into()).unwrap();
    }

    pub fn status(&self) -> Status {
        std::fs::read_to_string(self.dir.path().join("run/sync.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn file(&self, f: &str) -> PathBuf {
        self.dir.path().join("lite").join(f)
    }

    pub fn put(&self, f: &str, t: &str) {
        let tmp = self.file("x.tmp");
        std::fs::write(&tmp, t).unwrap();
        std::fs::rename(tmp, self.file(f)).unwrap();
    }

    pub fn text(&self, f: &str) -> String {
        std::fs::read_to_string(self.file(f)).unwrap_or_default()
    }

    /// Waits for `f` to hold.
    pub async fn until(&self, what: &str, f: impl Fn(&Pc) -> bool) {
        let end = Instant::now() + Duration::from_secs(45);
        while !f(self) {
            assert!(Instant::now() < end, "{}: {what}: {:?}\n{}", self.name, self.status(), self.text("settings.conf"));
            sleep(Duration::from_millis(30)).await;
        }
    }

    /// Has it an endpoint for its group? Its port is taken then.
    pub fn on_the_network(&self) -> bool {
        let port = std::fs::read_to_string(self.dir.path().join("data/port")).ok().and_then(|p| p.parse::<u16>().ok());
        port.is_some_and(|p| std::net::UdpSocket::bind(("127.0.0.1", p)).is_err())
    }

    /// Nobody is paired, and the endpoint goes, at the latest when the time to say
    /// goodbye is over, and the three seconds QUIC waits for an answer to its last word.
    pub async fn alone(&self) {
        self.until("alone", |p| p.status().computers.is_empty()).await;
        let from = Instant::now();
        self.until("off the network", |p| !p.on_the_network()).await;
        assert!(from.elapsed() < net::FAREWELL + Duration::from_secs(5), "{}: {:?}", self.name, from.elapsed());
    }

    pub fn id_of(&self, name: &str) -> String {
        self.status().computers.iter().find(|c| c.name == name).map(|c| c.id.clone()).unwrap_or_default()
    }
}

pub fn test<F: Future<Output = ()>>(f: F) {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    tokio::task::LocalSet::new().block_on(&rt, f);
}

pub async fn code(a: &Pc) -> (String, String) {
    a.say("pair");
    a.until("a code", |a| matches!(a.status().pairing, Pairing::Code { link, .. } if link.contains('?') || a.relay.is_some())).await;
    let Pairing::Code { code, link, .. } = a.status().pairing else { unreachable!() };
    (code, link)
}

pub async fn compare(a: &Pc, b: &Pc) {
    for p in [a, b] {
        p.until("a number", |p| matches!(p.status().pairing, Pairing::Compare { .. })).await;
    }
    let (Pairing::Compare { name: na, number: a1, .. }, Pairing::Compare { name: nb, number: b1, .. }) = (a.status().pairing, b.status().pairing) else { unreachable!() };
    assert_eq!((na.as_str(), nb.as_str(), a1), (b.name, a.name, b1));
}

pub async fn pair(a: &Pc, b: &Pc) {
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
