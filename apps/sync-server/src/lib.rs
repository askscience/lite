//! lite-sync-server: keeps the sealed documents of a person's computers for the ones that
//! are off. A program for any machine that is always on; it needs no desktop, knows no key
//! and calls nobody.
//!
//! What it may do and what it can see is in docs/sync-server.md and docs/sync.md. The
//! rules are lite-sync-core's `depot`, the protocol is lite-sync-net's `shop`; here is the
//! service around them: one thread, asleep until a computer calls. Until one was paired
//! there is no socket on the network at all.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use iroh::endpoint::Connection;
use iroh::Endpoint;
use lite_sync_core::config::Net;
use lite_sync_core::depot::{About, Depot};
use lite_sync_core::pair::{Code, Link, CODE_LIVES};
use lite_sync_core::status::Trouble;
use lite_sync_net::lan::Lan;
use lite_sync_net::net::{self, Gate, Person, Way};
use lite_sync_net::now;
use lite_sync_net::shop::{self, Served, STORE};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{mpsc, watch};
use tokio::task::{spawn_local, AbortHandle};
use tokio::time::{sleep, timeout};

pub mod config;
use config::Config;

pub struct Options {
    pub config: Config,
    /// `/var/lib/lite-sync-server`
    pub data: PathBuf,
    /// The socket the command line talks to: who may open it may do everything here.
    pub socket: PathBuf,
    /// Only this machine, for tests.
    pub loopback: bool,
}

/// What the command line is told, a line of JSON each.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "say", rename_all = "lowercase")]
pub enum Tell {
    Code { code: String, link: String, seconds: u64 },
    Ask { name: String, number: String },
    Done { name: String },
    Failed { why: Trouble },
    Status(Status),
    /// It left its group and deleted everything.
    Removed,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    pub name: String,
    pub id: String,
    /// How many computers it works for; 0: it was not paired.
    pub computers: usize,
    /// It left, and waits for one of the computers to tell it.
    pub leaving: bool,
    pub documents: usize,
    pub copies: usize,
    pub used: u64,
    pub limit: u64,
    pub days: u32,
    pub port: u16,
    pub addresses: Vec<String>,
}

/// Visits at the same time.
const VISITS: usize = 8;

enum Ev {
    Came(Connection),
    Served(Result<Served, net::Fault>),
    Heard(Vec<u8>, SocketAddr),
    Asked(UnixStream),
}

struct Up {
    ep: Endpoint,
    lan: Option<Rc<Lan>>,
    tasks: Vec<AbortHandle>,
}

struct Server {
    o: Options,
    depot: Rc<RefCell<Depot>>,
    gate: Gate,
    up: Option<Up>,
    visits: usize,
    tx: mpsc::UnboundedSender<Ev>,
}

/// Runs until its future is dropped. Must run in a `LocalSet`.
pub async fn run(o: Options) -> std::io::Result<()> {
    let depot = Rc::new(RefCell::new(Depot::open(&o.data, o.config.limits())?));
    if let Some(dir) = o.socket.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let _ = std::fs::remove_file(&o.socket);
    let door = UnixListener::bind(&o.socket)?;
    std::fs::set_permissions(&o.socket, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut s = Server { o, depot, gate: Gate::default(), up: None, visits: 0, tx };
    s.refresh().await?;
    let mut hourly = tokio::time::interval(Duration::from_secs(3600));
    loop {
        tokio::select! {
            Some(e) = rx.recv() => match e {
                Ev::Came(c) => s.came(c),
                Ev::Served(done) => {
                    s.visits -= 1;
                    match done {
                        Err(net::Fault::Refused(r)) => eprintln!("lite-sync-server: refused what a computer sent: {r}"),
                        Ok(Served::Out) => eprintln!("lite-sync-server: a computer of the group removed this server; everything of it is deleted"),
                        _ => {}
                    }
                    s.refresh().await?;
                }
                Ev::Heard(b, from) => s.heard(&b, from),
                Ev::Asked(c) => s.asked(c).await?,
            },
            c = door.accept() => {
                if let Ok((c, _)) = c {
                    let _ = s.tx.send(Ev::Asked(c));
                }
            }
            _ = hourly.tick() => {
                s.depot.borrow_mut().purge(now());
                s.refresh().await?;
            }
        }
    }
}

/// A line for whoever is at the other end of the socket.
async fn tell(c: &mut (impl AsyncWriteExt + Unpin), t: &Tell) -> bool {
    let line = serde_json::to_string(t).unwrap_or_default() + "\n";
    c.write_all(line.as_bytes()).await.is_ok()
}

impl Server {
    fn way(&self) -> Way {
        let relay = self.o.config.relay.clone();
        Way { net: if relay.is_empty() { Net::Local } else { Net::Own }, relay, bind: self.o.config.address, loopback: self.o.loopback, ..Way::default() }
    }

    async fn bind(&self, seed: &[u8; 32], alpn: &[u8], gate: Option<&Gate>) -> std::io::Result<Endpoint> {
        let port = self.o.config.port;
        // The endpoint before this one lets go of the port in a moment.
        for _ in 0..20 {
            let ep = net::bind(seed, port, &[alpn], &self.way(), gate).await.map_err(std::io::Error::other)?;
            if net::port_of(&ep) == port || port == 0 {
                return Ok(ep);
            }
            ep.close().await;
            sleep(Duration::from_millis(250)).await;
        }
        Err(std::io::Error::other(format!("UDP port {port} is taken by another program: choose another in the configuration")))
    }

    /// Listens when there is somebody to listen to, and to nobody else.
    async fn refresh(&mut self) -> std::io::Result<()> {
        let (members, out) = self.depot.borrow().callers();
        let wanted = !members.is_empty() || !out.is_empty();
        self.gate.set_to(members.into_iter().chain(out).collect(), BTreeSet::new());
        let me = self.depot.borrow().id();
        if self.up.as_ref().is_some_and(|u| !wanted || u.ep.id().as_bytes() != &me.0) {
            self.down().await;
        }
        if wanted && self.up.is_none() {
            let seed = self.depot.borrow().who().seed();
            let ep = self.bind(&seed, STORE, Some(&self.gate)).await?;
            let lan = Lan::open(self.o.loopback).map(Rc::new).map_err(|e| eprintln!("lite-sync-server: cannot hear calls on the local network: {e}")).ok();
            let mut tasks = Vec::new();
            let (tx, e) = (self.tx.clone(), ep.clone());
            tasks.push(spawn_local(async move {
                while let Some(incoming) = e.accept().await {
                    let tx = tx.clone();
                    spawn_local(async move {
                        if let Ok(Ok(c)) = timeout(Duration::from_secs(10), async { incoming.await }).await {
                            let _ = tx.send(Ev::Came(c));
                        }
                    });
                }
            }));
            if let Some(l) = lan.clone() {
                let tx = self.tx.clone();
                tasks.push(spawn_local(async move {
                    loop {
                        let (b, from) = l.heard().await;
                        let _ = tx.send(Ev::Heard(b, from));
                        sleep(Duration::from_millis(50)).await;
                    }
                }));
            }
            self.up = Some(Up { ep, lan, tasks: tasks.iter().map(|t| t.abort_handle()).collect() });
        }
        Ok(())
    }

    async fn down(&mut self) {
        if let Some(up) = self.up.take() {
            up.tasks.iter().for_each(|t| t.abort());
            let _ = timeout(Duration::from_secs(3), up.ep.close()).await;
        }
    }

    fn about(&self) -> About {
        let addrs = self.up.as_ref().map(|u| net::addrs(&u.ep, &self.way())).unwrap_or_default();
        About { name: self.o.config.shown_name(), addrs: addrs.iter().map(|a| a.to_string()).collect(), public: self.o.config.public.clone(), relay: self.o.config.relay.clone() }
    }

    fn came(&mut self, conn: Connection) {
        if self.visits >= VISITS {
            return conn.close(0u32.into(), b"");
        }
        self.visits += 1;
        let (depot, about, tx) = (self.depot.clone(), self.about(), self.tx.clone());
        spawn_local(async move {
            let done = shop::serve(&conn, &depot, &about).await;
            let _ = tx.send(Ev::Served(done));
        });
    }

    fn heard(&self, b: &[u8], from: SocketAddr) {
        let Some(Up { ep, lan: Some(lan), .. }) = &self.up else { return };
        if let Some((secret, call)) = shop::called(&self.depot.borrow(), ep, b, from) {
            let lan = lan.clone();
            spawn_local(async move {
                lan.listen();
                lan.call(&secret, call).await;
            });
        }
    }

    fn status(&self) -> Status {
        let d = self.depot.borrow();
        let (documents, copies) = d.count();
        let l = d.limits();
        let mut addresses = self.about().addrs;
        addresses.extend(self.o.config.public.iter().cloned());
        Status { name: self.o.config.shown_name(), id: d.id().to_string(), computers: d.group().map_or(0, |g| g.roster().members.len()), leaving: d.waits(), documents, copies, used: d.used(), limit: l.bytes, days: l.days, port: self.up.as_ref().map_or(self.o.config.port, |u| net::port_of(&u.ep)), addresses }
    }

    /// One command of the command line.
    async fn asked(&mut self, c: UnixStream) -> std::io::Result<()> {
        let (rx, mut tx) = c.into_split();
        let mut lines = BufReader::new(rx).lines();
        let Ok(Ok(Some(cmd))) = timeout(Duration::from_secs(2), lines.next_line()).await else { return Ok(()) };
        match cmd.trim() {
            "status" => {
                tell(&mut tx, &Tell::Status(self.status())).await;
            }
            "remove" => {
                self.depot.borrow_mut().leave(now());
                self.refresh().await?;
                tell(&mut tx, &Tell::Removed).await;
            }
            "pair" => {
                // One port is all it needs: the visits wait while a code is shown.
                self.down().await;
                let done = self.pair(&mut lines, &mut tx).await;
                self.refresh().await?;
                let t = match done {
                    Ok(name) => Tell::Done { name },
                    Err(why) => Tell::Failed { why },
                };
                tell(&mut tx, &t).await;
            }
            _ => {}
        }
        Ok(())
    }

    async fn pair(&mut self, lines: &mut tokio::io::Lines<BufReader<tokio::net::unix::OwnedReadHalf>>, tx: &mut tokio::net::unix::OwnedWriteHalf) -> Result<String, Trouble> {
        let broken = |e: std::io::Error| {
            eprintln!("lite-sync-server: {e}");
            Trouble::Lost
        };
        self.depot.borrow_mut().prepare().map_err(broken)?;
        let code = Code::new();
        let slow = code.clone();
        let keys = tokio::task::spawn_blocking(move || slow.keys()).await.map_err(|_| Trouble::Lost)?;
        let ep = self.bind(&keys.endpoint, net::PAIR, None).await.map_err(broken)?;
        let link = Link { code: code.clone(), addrs: net::addrs(&ep, &self.way()), public: self.o.config.public.clone() };
        let lan = Lan::open(self.o.loopback).ok();
        let (ask, mut asked) = mpsc::unbounded_channel();
        let (answer, said) = watch::channel(None);
        let person = Person { ask, answer: said, news: Box::new(|| {}) };
        let name = self.o.config.shown_name();
        let work = shop::take_on(&ep, Rc::new(keys), &self.depot, &name, person, lan.as_ref(), Duration::from_secs(CODE_LIVES));
        tokio::pin!(work);
        let mut there = tell(tx, &Tell::Code { code: code.shown(), link: link.text(), seconds: CODE_LIVES }).await;
        let done = loop {
            tokio::select! {
                done = &mut work => break done,
                Some(q) = asked.recv() => {
                    there = tell(tx, &Tell::Ask { name: q.name, number: q.number }).await;
                }
                l = lines.next_line(), if there => match l {
                    Ok(Some(l)) => {
                        let _ = answer.send(Some(l.trim() == "yes"));
                    }
                    // Nobody is there any more: that is a no.
                    _ => {
                        there = false;
                        if answer.send(Some(false)).is_err() || asked.is_empty() {
                            break Err(Trouble::Refused);
                        }
                    }
                }
            }
        };
        let _ = timeout(Duration::from_secs(3), ep.close()).await;
        done
    }
}
