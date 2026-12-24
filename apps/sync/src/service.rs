//! What runs while sync is on. One thread, asleep nearly always: it wakes for a message,
//! a file that changed, a call on the network, a computer that connects, and once a
//! minute to notice that the machine slept or that it is time to look for who was away.
//!
//! With nobody paired there is no endpoint at all: only the message socket and the watch
//! on the files are open, and nothing is on the network. Whoever removes the last other
//! computer keeps it a few seconds more, to tell that one ([`FAREWELL`]).
//!
//! A server is visited when there is news here, once an hour, and every ten minutes while
//! one of the computers is away and may have left something there. It never calls.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use iroh::endpoint::Connection;
use iroh::{Endpoint, Watcher};
use lite_sync_core::config::{clean_name, clean_relay, Config, Net};
use lite_sync_core::browser;
use lite_sync_core::crypto::random;
use lite_sync_core::id::Id;
use lite_sync_core::items::{self, Touched, ITEMS};
use lite_sync_core::jar::{self, Jar, Passing};
use lite_sync_core::pair::{Code, Link, CODE_LIVES};
use lite_sync_core::paper::Paper;
use lite_sync_core::shelf::call_secret;
use lite_sync_core::status::{self, Computer, Hand, HandTrouble, Pairing, Past, Restore, Server, State, Status, Trouble};
use lite_sync_core::store::{About, Store, Taken};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::{spawn_local, AbortHandle};
use tokio::time::{sleep, timeout, Instant};

use crate::hand::{self, Not, Offer, HAND};
use crate::lan::{self, Call, Lan};
use crate::net::{self, Fault, Gate, Person, Question, Way, FAREWELL, SYNC};
use crate::watch::Watch;
use crate::{now, shop};

pub struct Options {
    /// `~/.config/lite`
    pub config: PathBuf,
    /// `~/.local/share/lite/sync`
    pub data: PathBuf,
    /// `~/.local/share/lite/browser`: the browser's database and its cookies.
    pub browser: PathBuf,
    /// Where the state for the settings page goes; what passes between this and the
    /// browser is laid beside it.
    pub status: PathBuf,
    /// Only this machine, for tests.
    pub loopback: bool,
    /// For tests with a relay of their own ([`Way::certificates`]).
    pub certificates: Option<iroh::tls::CaTlsConfig>,
    pub relay_only: bool,
    /// For tests: no call on the local network gets through ([`Way::quiet`]).
    pub quiet: bool,
    /// How often it looks around; a computer that was away is tried again every tenth
    /// time. A minute, but for tests.
    pub minute: Duration,
    /// Files were written: the apps are to read them.
    pub changed: Box<dyn Fn(Touched)>,
    /// The state for the settings page is new.
    pub told: Box<dyn Fn()>,
    /// A message to the browser; false when it does not run.
    pub ask_browser: Rc<dyn Fn(&str) -> bool>,
    /// Another computer asks something: the page is to be seen.
    pub asked: Box<dyn Fn()>,
}

/// Why the service ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// Sync was switched off.
    Off,
    /// Asked to quit, or the session is over.
    Quit,
}

enum Ev {
    Files,
    Heard(Vec<u8>, SocketAddr),
    Came(Connection),
    Met { id: Id, called: bool, done: Result<(Taken, bool), Fault> },
    /// The network changed, or the relay did.
    Moved,
    /// Of the pairing with this number, for what is left of one that was given up.
    Code(u64, String),
    Ask(u64, Question),
    Paired(u64, Result<String, Trouble>),
    /// The pairing under way brought news: another key here, or somebody out.
    News,
    /// Everybody who could be told that this computer leaves was.
    Left,
    /// A removed computer knows it now.
    Told(Id),
    /// The same of one that came here, or it went without a word.
    Said(Id, bool),
    /// It could not be told in time.
    Parted(Id),
    /// A server that is out is to be told, at these addresses.
    Goodbye(Id, Vec<String>),
    /// The sites with sign-ins here.
    Sites(Option<Vec<String>>),
    /// Of the handing over with this number.
    Hand(u64, Hand),
    /// Another computer offers sign-ins; the answer goes back.
    Offered(u64, Id, Offer, oneshot::Sender<bool>),
    /// What the yes waits for: the browser to be closed, or opened once.
    HandWaits(u64, bool, bool),
    Restored(Restore, Touched),
}

/// How often visits of the browser are looked for: a page a minute is not a call a minute.
const HISTORY_EVERY: Duration = Duration::from_secs(600);
/// How long the recovery code is shown, and cookies wait for the browser to start.
const TEN_MINUTES: Duration = Duration::from_secs(600);

#[derive(Default)]
struct Peer {
    server: bool,
    state: State,
    relayed: bool,
    /// Where it called from, on this network.
    lan: Option<SocketAddr>,
    calling: bool,
    /// Something is new since the call under way began.
    again: bool,
    /// It called while it was being called: worth another try if that one fails, for the
    /// call may have come from a new address.
    heard: bool,
    tasks: Vec<AbortHandle>,
    /// When it last went well, and when a call of its was last answered.
    met: Option<Instant>,
    answered: Option<Instant>,
}

impl Peer {
    /// It called. Whether to connect to it now: the same call comes by multicast and by
    /// broadcast, and somebody else may repeat it, but there is one answer.
    fn called_from(&mut self, at: SocketAddr) -> bool {
        self.lan = Some(at);
        if self.calling {
            self.heard = true;
            return false;
        }
        let lately = |t: Option<Instant>| t.is_some_and(|t| t.elapsed() < Duration::from_secs(2));
        if lately(self.answered) || lately(self.met) {
            return false;
        }
        self.answered = Some(Instant::now());
        true
    }
}

struct Up {
    ep: Endpoint,
    lan: Option<Rc<Lan>>,
    tasks: Vec<AbortHandle>,
    since: Instant,
}

struct Service {
    o: Options,
    cfg: Config,
    store: Rc<RefCell<Store>>,
    gate: Gate,
    up: Option<Up>,
    peers: BTreeMap<Id, Peer>,
    /// Removed ones being told so. Until then the endpoint stays.
    parting: BTreeMap<Id, AbortHandle>,
    pairing: Pairing,
    pair_task: Option<AbortHandle>,
    answer: Option<watch::Sender<Option<bool>>>,
    /// The number of the pairing under way.
    turn: u64,
    called: Option<Instant>,
    /// Visits not looked for yet, and when they last were.
    visits: bool,
    looked: Option<Instant>,
    /// What the browser was told last: whether logins are shared, and as whom.
    shares: Option<(bool, Id)>,
    paper: Option<(Paper, Instant)>,
    hand: Hand,
    hand_turn: u64,
    hand_task: Option<AbortHandle>,
    hand_answer: Option<oneshot::Sender<bool>>,
    restore: Restore,
    /// How many that are out are here and being told.
    saying: u32,
    leaving: bool,
    tx: mpsc::UnboundedSender<Ev>,
    shown: Option<Status>,
}

/// Runs until sync is switched off or `msgs` ends. Must run in a `LocalSet`.
pub async fn run(o: Options, mut msgs: mpsc::UnboundedReceiver<String>) -> std::io::Result<End> {
    let store = Rc::new(RefCell::new(Store::open(&o.data, &o.config, &o.browser.join("browser.db"))?));
    let cfg = Config::load(&o.config.join("sync.json"));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let files = Watch::new(&o.config)?;
    let say = tx.clone();
    let watching = spawn_local(async move {
        while files.changed().await.is_ok() {
            // Settings are often written several times in a row (a slider).
            sleep(Duration::from_millis(700)).await;
            if say.send(Ev::Files).is_err() {
                return;
            }
        }
    });
    let mut s = Service { o, cfg, store, gate: Gate::default(), up: None, peers: BTreeMap::new(), parting: BTreeMap::new(), pairing: Pairing::None, pair_task: None, answer: None, turn: 0, called: None, visits: false, looked: None, shares: None, paper: None, hand: Hand::None, hand_turn: 0, hand_task: None, hand_answer: None, restore: Restore::None, saying: 0, leaving: false, tx, shown: None };
    if !s.store.borrow().is_member(&s.store.borrow().id()) {
        // Stopped while it was leaving.
        s.reset();
    }
    s.look();
    s.refresh().await;
    let (mut wall, mut clock) = (now(), Instant::now());
    let mut minutes = 0u32;
    let end = loop {
        s.show();
        // On the minute by the wall's clock, the same for everybody: two computers that
        // look for each other at once also get through each other's firewall.
        let every = s.o.minute.as_millis() as u64;
        let next = Duration::from_millis(every - now() % every);
        let shown = s.paper.as_ref().map(|(_, at)| *at + TEN_MINUTES);
        tokio::select! {
            m = msgs.recv() => match m {
                Some(m) => if let Some(end) = s.message(&m).await { break end },
                None => break End::Quit,
            },
            Some(e) = rx.recv() => s.event(e).await,
            _ = tokio::time::sleep_until(shown.unwrap_or_else(Instant::now)), if shown.is_some() => s.paper = None,
            _ = sleep(next), if s.up.is_some() => {
                minutes = minutes.wrapping_add(1);
                let slept = (now() as i64 - wall as i64) - clock.elapsed().as_millis() as i64;
                (wall, clock) = (now(), Instant::now());
                let round = now() / every;
                if s.visits && s.looked.is_none_or(|t| t.elapsed() >= HISTORY_EVERY) && s.look() {
                    s.push(None);
                }
                if slept > 20_000 {
                    s.moved().await;
                } else if round % 10 == 0 {
                    s.look_for_the_others(round % 60 == 0).await;
                }
            }
        }
        if s.up.is_none() {
            (wall, clock) = (now(), Instant::now());
        }
    };
    watching.abort();
    s.stop_pairing();
    if let Some(ep) = s.down() {
        // A word to who is connected, not more.
        let _ = timeout(Duration::from_secs(1), ep.close()).await;
    }
    s.stop_hand();
    if end == End::Off {
        s.store.borrow().share(&BTreeSet::new());
    }
    let _ = std::fs::remove_file(&s.o.status);
    (s.o.told)();
    Ok(end)
}

impl Service {
    fn way(&self) -> Way {
        Way { net: self.cfg.net, relay: self.cfg.relay.clone(), loopback: self.o.loopback, certificates: self.o.certificates.clone(), relay_only: self.o.relay_only, quiet: self.o.quiet, ..Way::default() }
    }

    fn save_config(&self) {
        let path = self.o.config.join("sync.json");
        if let Err(e) = items::write(&path, self.cfg.text().as_bytes(), 0o600) {
            eprintln!("lite-sync: {}: {e}", path.display());
        }
    }

    // ---------- the network, when there is somebody to talk to ----------

    /// Brings the endpoint up or down as the group asks, and the gate up to date.
    async fn refresh(&mut self) {
        self.gate.set(&self.store.borrow());
        let me = self.store.borrow().id();
        if self.up.as_ref().is_some_and(|u| u.ep.id().as_bytes() != &me.0) {
            self.close_all();
        }
        let now_as = (self.cfg.items.contains(browser::PASSWORDS), me);
        if self.shares != Some(now_as) {
            self.store.borrow().share(&self.cfg.items);
            self.shares = Some(now_as);
        }
        let servers = self.store.borrow().servers();
        let others: Vec<Id> = self.store.borrow().others().into_iter().chain(servers.iter().copied()).collect();
        self.peers.retain(|id, p| {
            let stays = others.contains(id);
            if !stays {
                // What is under way with one that is out stops here.
                p.tasks.drain(..).for_each(|t| t.abort());
            }
            stays
        });
        for id in &others {
            self.peers.entry(*id).or_default().server = servers.contains(id);
        }
        if others.is_empty() {
            if !self.parting.is_empty() {
                return;
            }
            if let Some(ep) = self.down() {
                spawn_local(async move { ep.close().await });
            }
        } else if self.up.is_none() {
            self.start().await;
        }
    }

    async fn start(&mut self) {
        let way = self.way();
        let port_file = self.o.data.join("port");
        let port = std::fs::read_to_string(&port_file).ok().and_then(|p| p.trim().parse().ok()).unwrap_or(0);
        let seed = self.store.borrow().who().seed();
        let ep = match net::bind(&seed, port, &[SYNC, HAND], &way, Some(&self.gate)).await {
            Ok(ep) => ep,
            Err(e) => return eprintln!("lite-sync: no network: {e}"),
        };
        // The same port next time: the others may know it, and firewalls too.
        if net::port_of(&ep) != port {
            let _ = items::write(&port_file, net::port_of(&ep).to_string().as_bytes(), 0o600);
        }
        let lan = if way.relay_only || way.quiet { None } else { Lan::open(way.loopback).map(Rc::new).map_err(|e| eprintln!("lite-sync: no calls on the local network: {e}")).ok() };
        let mut tasks = Vec::new();
        let (tx, e) = (self.tx.clone(), ep.clone());
        tasks.push(spawn_local(async move {
            while let Some(incoming) = e.accept().await {
                let tx = tx.clone();
                spawn_local(async move {
                    // The gate has looked at it when this is done.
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
                    // Nobody has twenty things to say in a second.
                    sleep(Duration::from_millis(50)).await;
                }
            }));
        }
        let (tx, mut at) = (self.tx.clone(), ep.watch_addr());
        tasks.push(spawn_local(async move {
            while at.updated().await.is_ok() {
                sleep(Duration::from_secs(2)).await;
                let _ = tx.send(Ev::Moved);
            }
        }));
        if way.relayed() {
            let (tx, mut at) = (self.tx.clone(), ep.home_relay_status());
            tasks.push(spawn_local(async move {
                sleep(Duration::from_secs(12)).await;
                loop {
                    let _ = tx.send(Ev::Moved);
                    if at.updated().await.is_err() {
                        return;
                    }
                    sleep(Duration::from_secs(5)).await;
                }
            }));
        }
        self.up = Some(Up { ep, lan, tasks: tasks.iter().map(|t| t.abort_handle()).collect(), since: Instant::now() });
        self.tell();
        self.call_out(&[0, 2, 8]);
        self.dial_all();
    }

    fn down(&mut self) -> Option<Endpoint> {
        let up = self.up.take()?;
        up.tasks.iter().for_each(|t| t.abort());
        std::mem::take(&mut self.parting).into_values().for_each(|t| t.abort());
        for p in self.peers.values_mut() {
            p.tasks.drain(..).for_each(|t| t.abort());
            *p = Peer { state: if p.state == State::Busy { State::Away } else { p.state }, server: p.server, ..Peer::default() };
        }
        Some(up.ep)
    }

    /// Calls the others on the local network, after each of `secs`.
    fn call_out(&mut self, secs: &'static [u64]) {
        let secret = self.store.borrow().group().key().map(|k| *k.secret());
        if let Some(s) = secret.filter(|_| self.peers.values().any(|p| !p.server)) {
            self.call_with(s, false, secs);
        }
        // A server knows no secret of the group: it is called by its own name, and answers.
        let servers: Vec<Id> = self.peers.iter().filter(|(_, p)| p.server && p.lan.is_none()).map(|(id, _)| *id).collect();
        for id in servers {
            self.call_with(call_secret(&id), true, secs);
        }
    }

    fn call_with(&mut self, secret: [u8; 32], ask: bool, secs: &'static [u64]) {
        let Some(Up { ep, lan: Some(lan), .. }) = &self.up else { return };
        let (lan, call) = (lan.clone(), Call::new(self.store.borrow().id(), net::port_of(ep), ask));
        self.called = Some(Instant::now());
        spawn_local(async move {
            let from = Instant::now();
            for s in secs {
                tokio::time::sleep_until(from + Duration::from_secs(*s)).await;
                lan.listen();
                lan.call(&secret, call).await;
            }
        });
    }

    /// Exchanges with one computer; when that is under way, once more after.
    fn dial(&mut self, id: Id) {
        let way = self.way();
        let Some(up) = &self.up else { return };
        let Some(p) = self.peers.get_mut(&id) else { return };
        p.heard = false;
        if p.calling {
            p.again = true;
            return;
        }
        let about = self.store.borrow().about(&id);
        let known: Vec<SocketAddr> = p.lan.into_iter().chain(about.addrs.iter().filter_map(|a| a.parse().ok())).collect();
        if p.server {
            p.calling = true;
            if p.state != State::Away {
                p.state = State::Busy;
            }
            let (ep, store, shared, tx) = (up.ep.clone(), self.store.clone(), self.cfg.items.clone(), self.tx.clone());
            let t = spawn_local(async move {
                let done = match net::route_to_server(&ep, &way, &id, &known, &about.public, &about.relay).await {
                    Some(to) => shop::visit(&ep, to, &store, &shared).await,
                    None => Err(Fault::Lost),
                };
                let _ = tx.send(Ev::Met { id, called: true, done });
            });
            p.tasks.retain(|t| !t.is_finished());
            p.tasks.push(t.abort_handle());
            return;
        }
        let Some(to) = net::route(&up.ep, &way, &id, &known, &about.relay) else {
            p.state = if p.state == State::Synced { p.state } else { State::Away };
            return;
        };
        p.calling = true;
        if p.state != State::Away {
            // One that was away is looked for, which is not yet talking to it.
            p.state = State::Busy;
        }
        let (ep, store, shared, tx) = (up.ep.clone(), self.store.clone(), self.cfg.items.clone(), self.tx.clone());
        let t = spawn_local(async move {
            let done = net::meet(&ep, to, &store, &shared).await;
            let _ = tx.send(Ev::Met { id, called: true, done });
        });
        p.tasks.retain(|t| !t.is_finished());
        p.tasks.push(t.abort_handle());
    }

    fn dial_all(&mut self) {
        let ids: Vec<Id> = self.peers.keys().copied().collect();
        ids.into_iter().for_each(|id| self.dial(id));
    }

    /// News from here goes to everybody, at once where the way is known, else by a call.
    fn push(&mut self, but: Option<Id>) {
        let ids: Vec<Id> = self.peers.keys().filter(|i| Some(**i) != but).copied().collect();
        for id in &ids {
            self.dial(*id);
        }
        if ids.iter().any(|id| !self.peers[id].calling) {
            self.call_out(&[0]);
        }
    }

    /// Tells `id`, which is out, that it is: goes there, and is there for it to come. For
    /// a short time ([`FAREWELL`]); after that it hears when the two meet.
    fn part(&mut self, id: Id, known: &[SocketAddr], relay: &str, public: Option<Vec<String>>) {
        let Some(up) = &self.up else { return };
        let Some(words) = self.store.borrow().farewell(&id) else { return };
        let way = self.way();
        let to = net::route(&up.ep, &way, &id, known, relay);
        let (ep, tx, known, relay) = (up.ep.clone(), self.tx.clone(), known.to_vec(), relay.to_string());
        let t = spawn_local(async move {
            let server = public.is_some();
            let told = async {
                let to = match public {
                    Some(p) => net::route_to_server(&ep, &way, &id, &known, &p, &relay).await,
                    None => to,
                };
                loop {
                    if let Some(to) = &to {
                        if net::go_and_part(&ep, to.clone(), &words, server).await {
                            return;
                        }
                    }
                    sleep(Duration::from_millis(300)).await;
                }
            };
            let told = timeout(FAREWELL, told).await.is_ok();
            let _ = tx.send(if told { Ev::Told(id) } else { Ev::Parted(id) });
        });
        if let Some(old) = self.parting.insert(id, t.abort_handle()) {
            old.abort();
        }
    }

    async fn remove(&mut self, id: Id) {
        let Some(p) = self.peers.get(&id) else { return };
        let server = p.server;
        // Where it is, and the key it knows, before both are forgotten.
        let (known, relay, public, secret) = {
            let store = self.store.borrow();
            let about = store.about(&id);
            (p.lan.into_iter().chain(about.addrs.iter().filter_map(|a| a.parse().ok())).collect::<Vec<SocketAddr>>(), about.relay, server.then_some(about.public), store.group().key().map(|k| *k.secret()))
        };
        self.store.borrow_mut().remove(id, now());
        self.gate.set(&self.store.borrow());
        self.part(id, &known, &relay, public);
        self.refresh().await;
        if let Some(s) = secret.filter(|_| !server) {
            // It may have another address by now: it hears this and comes.
            self.call_with(s, false, &[0]);
        }
        self.push(None);
    }

    async fn look_for_the_others(&mut self, all: bool) {
        // What one that is away has to say may be on a server.
        let away = self.peers.values().any(|p| !p.server && p.state != State::Synced);
        let ids: Vec<Id> = self.peers.iter().filter(|(_, p)| all || p.state != State::Synced || (p.server && away)).map(|(id, _)| *id).collect();
        // Servers that were off when they were removed.
        for (id, at) in self.store.borrow().goodbyes() {
            if !self.parting.contains_key(&id) {
                let _ = self.tx.send(Ev::Goodbye(id, at));
            }
        }
        if !ids.is_empty() {
            self.call_out(&[0]);
            ids.into_iter().for_each(|id| self.dial(id));
        }
    }

    async fn moved(&mut self) {
        if let Some(up) = &self.up {
            up.ep.network_change().await;
        }
        for p in self.peers.values_mut() {
            p.lan = None;
        }
        self.tell();
        self.call_out(&[0, 2]);
        self.dial_all();
    }

    /// What the others may know of this computer: carried along, no reason to call.
    fn tell(&mut self) -> bool {
        let Some(up) = &self.up else { return false };
        let relay = up.ep.addr().relay_urls().next().map(|r| r.to_string()).unwrap_or_default();
        let addrs = net::addrs(&up.ep, &self.way()).iter().map(|a| a.to_string()).collect();
        let about = About { name: self.cfg.shown_name(), items: self.cfg.items.iter().cloned().collect(), addrs, relay, public: Vec::new() };
        self.store.borrow_mut().tell(&about, now())
    }

    /// Looks for changes made here.
    fn look(&mut self) -> bool {
        self.visits = false;
        self.looked = Some(Instant::now());
        self.store.borrow_mut().scan(&self.cfg.items, now())
    }

    // ---------- events ----------

    async fn event(&mut self, e: Ev) {
        match e {
            Ev::Files => {
                if self.look() {
                    self.push(None);
                }
            }
            Ev::Heard(b, from) => self.heard(&b, from),
            Ev::Came(conn) if conn.alpn() == HAND => self.offered(conn),
            Ev::Came(conn) => {
                let id = net::id_of(&conn);
                let Some(p) = self.peers.get_mut(&id).filter(|p| !p.server) else {
                    let Some(words) = self.store.borrow().farewell(&id) else { return conn.close(1u32.into(), b"") };
                    if self.saying >= 4 {
                        return conn.close(0u32.into(), b"");
                    }
                    self.saying += 1;
                    let tx = self.tx.clone();
                    spawn_local(async move {
                        let told = net::part(&conn, &words, false).await;
                        let _ = tx.send(Ev::Said(id, told));
                    });
                    return;
                };
                p.tasks.retain(|t| !t.is_finished());
                if p.tasks.len() > 4 {
                    return conn.close(0u32.into(), b"");
                }
                p.state = State::Busy;
                let (store, shared, tx) = (self.store.clone(), self.cfg.items.clone(), self.tx.clone());
                let t = spawn_local(async move {
                    let done = net::exchange(&conn, &store, &shared, false).await;
                    let _ = tx.send(Ev::Met { id, called: false, done });
                });
                p.tasks.push(t.abort_handle());
            }
            Ev::Met { id, called, done } => self.met(id, called, done).await,
            Ev::Moved => {
                if self.tell() && !self.leaving {
                    // A new address is worth a call to who was away.
                    self.look_for_the_others(false).await;
                }
            }
            Ev::Code(turn, l) => {
                if let Pairing::Code { link, .. } = &mut self.pairing {
                    if turn == self.turn {
                        *link = l;
                    }
                }
            }
            Ev::Ask(turn, q) => {
                if turn == self.turn {
                    self.pairing = Pairing::Compare { name: q.name, number: q.number, said: false, server: q.server };
                }
            }
            Ev::Goodbye(id, at) => {
                let known: Vec<SocketAddr> = at.iter().filter_map(|a| a.parse().ok()).collect();
                self.part(id, &known, "", Some(at));
            }
            Ev::Sites(found) => {
                self.hand = match found {
                    Some(sites) if !sites.is_empty() => Hand::Sites { sites },
                    _ => Hand::Failed { why: HandTrouble::Empty },
                };
            }
            Ev::Hand(turn, h) => {
                if turn == self.hand_turn {
                    self.hand = h;
                    self.hand_task = None;
                    self.hand_answer = None;
                }
            }
            Ev::Offered(turn, id, o, answer) => {
                if turn == self.hand_turn {
                    let from = self.name_of(&id);
                    self.hand = Hand::Ask { from, sites: o.sites, count: o.count, said: false, open: false, never: false };
                    self.hand_answer = Some(answer);
                    (self.o.asked)();
                }
            }
            Ev::HandWaits(turn, opened, no_place) => {
                if let Hand::Ask { open, never, .. } = &mut self.hand {
                    if turn == self.hand_turn {
                        (*open, *never) = (opened, no_place);
                    }
                }
            }
            Ev::Restored(r, t) => {
                self.restore = r;
                if t != Touched::default() {
                    (self.o.changed)(t);
                    self.push(None);
                }
            }
            Ev::Paired(turn, done) => {
                if turn == self.turn {
                    self.pair_task = None;
                    self.answer = None;
                    self.pairing = match done {
                        Ok(name) if name.is_empty() => Pairing::Recovered,
                        Ok(name) => Pairing::Done { name },
                        Err(why) => Pairing::Failed { why },
                    };
                }
                self.look();
                self.refresh().await;
                self.push(None);
            }
            Ev::News => {
                self.refresh().await;
                self.push(None);
            }
            Ev::Said(id, told) => {
                self.saying -= 1;
                if told {
                    self.told(id).await;
                }
            }
            Ev::Told(id) => self.told(id).await,
            Ev::Parted(id) => {
                self.parting.remove(&id);
                self.refresh().await;
            }
            Ev::Left => {
                if std::mem::take(&mut self.leaving) {
                    self.start_anew().await;
                }
            }
        }
    }

    fn heard(&mut self, b: &[u8], from: SocketAddr) {
        let store = self.store.borrow();
        let server = store.servers().into_iter().find_map(|id| lan::read(&call_secret(&id), b, from).filter(|(c, _)| c.id == id && !c.ask));
        let call = server.or_else(|| store.group().keys().find_map(|k| lan::read(k.secret(), b, from)));
        let me = store.id();
        drop(store);
        let Some((c, at)) = call.filter(|(c, _)| c.id != me) else { return };
        match self.peers.get_mut(&c.id) {
            Some(p) => {
                if p.called_from(at) {
                    self.dial(c.id);
                }
            }
            // One that is out and is back now.
            None if !self.parting.contains_key(&c.id) => self.part(c.id, &[at], "", None),
            None => {}
        }
    }

    async fn told(&mut self, id: Id) {
        self.store.borrow_mut().told(&id);
        if let Some(t) = self.parting.remove(&id) {
            t.abort();
        }
        self.refresh().await;
    }

    async fn met(&mut self, id: Id, called: bool, done: Result<(Taken, bool), Fault>) {
        let Some(p) = self.peers.get_mut(&id) else { return };
        if called {
            p.calling = false;
        }
        let more = done.as_ref().is_ok_and(|(t, _)| t.more);
        let again = called && (std::mem::take(&mut p.again) || more || (std::mem::take(&mut p.heard) && done.is_err()));
        match done {
            Ok((taken, relayed)) => {
                p.state = State::Synced;
                p.relayed = relayed;
                p.met = Some(Instant::now());
                self.store.borrow_mut().meeting_done(id, now());
                if taken.touched != Touched::default() {
                    (self.o.changed)(taken.touched);
                }
                // Who is in the group may have changed too.
                self.refresh().await;
                if taken.changed {
                    self.push(Some(id));
                }
            }
            Err(Fault::Removed) if self.leaving => {}
            // Said to the key before this one: a pairing brought the news already.
            Err(Fault::Removed) if self.up.as_ref().is_none_or(|u| u.ep.id().as_bytes() != &self.store.borrow().id().0) => {
                self.refresh().await;
                return;
            }
            Err(Fault::Removed) => {
                self.start_anew().await;
                // One that is being paired again hears it in the midst of that.
                if self.pair_task.is_none() {
                    self.pairing = Pairing::Failed { why: Trouble::Removed };
                }
                return;
            }
            Err(f) => {
                if let Fault::Refused(r) = f {
                    eprintln!("lite-sync: refused what {id:?} sent: {r}");
                }
                let known = p.met.is_some_and(|m| m.elapsed() < Duration::from_secs(20));
                p.state = match f {
                    Fault::Unknown | Fault::Gone => State::Refused,
                    _ if known => State::Synced,
                    _ => State::Away,
                };
                if called && !known && !again {
                    p.lan = None;
                }
                self.refresh().await;
                // It may be here with another address.
                if called && f == Fault::Lost && self.called.is_none_or(|c| c.elapsed() > Duration::from_secs(30)) {
                    self.call_out(&[0]);
                }
            }
        }
        if again {
            self.dial(id);
        }
    }

    /// This computer is out of its group: a new key, nobody paired.
    async fn start_anew(&mut self) {
        self.close_all();
        self.stop_hand();
        self.paper = None;
        self.reset();
        self.refresh().await;
    }

    fn reset(&mut self) {
        if let Err(e) = self.store.borrow_mut().reset() {
            eprintln!("lite-sync: {e}");
        }
    }

    fn close_all(&mut self) {
        if let Some(ep) = self.down() {
            spawn_local(async move { ep.close().await });
        }
    }

    // ---------- messages ----------

    async fn message(&mut self, m: &str) -> Option<End> {
        let (word, rest) = m.trim().split_once(' ').unwrap_or((m.trim(), ""));
        let rest = rest.trim();
        match word {
            "off" => {
                self.cfg.on = false;
                self.save_config();
                return Some(End::Off);
            }
            "quit" => return Some(End::Quit),
            "name" => {
                self.cfg.name = clean_name(rest);
                self.save_config();
                if self.tell() {
                    self.push(None);
                }
            }
            "item" => {
                let Some((item, on)) = rest.split_once(' ').filter(|(i, _)| ITEMS.contains(i)) else { return None };
                let new = if on.trim() == "1" { self.cfg.items.insert(item.into()) } else { self.cfg.items.remove(item) };
                if new {
                    self.save_config();
                    self.look();
                    self.tell();
                    self.push(None);
                }
            }
            "net" => {
                let (kind, relay) = rest.split_once(' ').unwrap_or((rest, ""));
                let Some(net) = Net::ALL.into_iter().find(|n| n.id() == kind) else { return None };
                let relay = clean_relay(relay);
                if net == Net::Own && relay.is_none() && self.cfg.relay.is_empty() {
                    return None;
                }
                let was = (self.cfg.net, self.cfg.relay.clone());
                self.cfg.net = net;
                if let Some(r) = relay {
                    self.cfg.relay = r;
                }
                self.save_config();
                if (self.cfg.net, self.cfg.relay.clone()) != was {
                    self.stop_pairing();
                    self.close_all();
                    self.refresh().await;
                }
            }
            "pair" => self.pair(None).await,
            "join" => match Link::read(rest) {
                Some(l) => self.pair(Some(l)).await,
                None => {
                    self.stop_pairing();
                    self.pairing = Pairing::Failed { why: Trouble::Code };
                }
            },
            "yes" | "no" => {
                if let (Some(a), Pairing::Compare { said, .. }) = (&self.answer, &mut self.pairing) {
                    *said = word == "yes";
                    let _ = a.send(Some(word == "yes"));
                }
            }
            "pair-stop" => self.stop_pairing(),
            "remove" => {
                if let (Ok(id), false) = (rest.parse::<Id>(), self.leaving) {
                    self.remove(id).await;
                }
            }
            "leave" => {
                if !self.peers.is_empty() && !self.leaving {
                    self.leaving = true;
                    self.store.borrow_mut().leave();
                    self.dial_all();
                    let tx = self.tx.clone();
                    spawn_local(async move {
                        sleep(FAREWELL).await;
                        let _ = tx.send(Ev::Left);
                    });
                }
            }
            "undo" => {
                let t = rest.parse().ok().and_then(|n| self.store.borrow_mut().undo(n, now()));
                if let Some(t) = t {
                    (self.o.changed)(t);
                    self.push(None);
                }
            }
            // The browser changed something it shares.
            "browser" => {
                if !self.cfg.items.contains(rest) || !browser::ITEMS.contains(&rest) {
                    return None;
                }
                let lately = self.looked.is_some_and(|t| t.elapsed() < HISTORY_EVERY);
                if rest == browser::HISTORY && lately {
                    self.visits = true;
                } else if self.look() {
                    self.push(None);
                }
            }
            // A code to write down, in the place of the one before it.
            "paper" => {
                if !self.peers.is_empty() && !self.leaving {
                    let made = self.store.borrow_mut().new_paper(now());
                    match made {
                        Ok(p) => self.paper = Some((p, Instant::now())),
                        Err(e) => eprintln!("lite-sync: no recovery code: {e}"),
                    }
                    self.look();
                    self.gate.set(&self.store.borrow());
                    self.push(None);
                }
            }
            "paper-seen" => self.paper = None,
            "paper-drop" => {
                self.paper = None;
                self.store.borrow_mut().drop_papers(now());
                self.gate.set(&self.store.borrow());
                self.push(None);
            }
            "recover" => self.recover(rest).await,
            "restore" => self.bring_back(rest),
            "hand-sites" => {
                self.stop_hand();
                let (tx, door, cookies, run) = (self.tx.clone(), self.o.ask_browser.clone(), self.cookies(), self.run_dir());
                spawn_local(async move {
                    let passing = passing(&*door, &run).await;
                    let _ = tx.send(Ev::Sites(jar::sites(&cookies, &passing, now())));
                });
            }
            "hand" => self.hand_over(rest),
            "hand-yes" | "hand-no" => {
                if let (Some(a), Hand::Ask { said, .. }) = (self.hand_answer.take(), &mut self.hand) {
                    *said = word == "hand-yes";
                    let _ = a.send(word == "hand-yes");
                }
            }
            "hand-stop" => self.stop_hand(),
            "now" => {
                self.look();
                self.call_out(&[0]);
                self.dial_all();
            }
            // The page opened: it wants the state again.
            "status" => {
                self.shown = None;
                if self.restore != Restore::Busy {
                    self.restore = Restore::None;
                }
            }
            _ => {}
        }
        None
    }

    fn stop_pairing(&mut self) {
        self.turn += 1;
        if let Some(a) = self.answer.take() {
            let _ = a.send(Some(false));
        }
        if let Some(t) = self.pair_task.take() {
            // The other one hears the no first.
            if matches!(self.pairing, Pairing::Compare { .. }) {
                spawn_local(async move {
                    sleep(Duration::from_secs(1)).await;
                    t.abort();
                });
            } else {
                t.abort();
            }
        }
        self.pairing = Pairing::None;
    }

    /// Shows a code, or goes to the computer that shows `link`'s.
    async fn pair(&mut self, link: Option<Link>) {
        self.stop_pairing();
        if std::mem::take(&mut self.leaving) {
            // Now, not with the pairing half done.
            self.start_anew().await;
        }
        let shows = link.is_none();
        let link = link.unwrap_or_else(|| Link { code: Code::new(), addrs: Vec::new(), public: Vec::new() });
        self.pairing = if shows { Pairing::Code { code: link.code.shown(), link: link.text(), until: now() + CODE_LIVES * 1000 } } else { Pairing::Joining };
        let (answer, said) = watch::channel(None);
        self.answer = Some(answer);
        let (tx, turn) = (self.tx.clone(), self.turn);
        let (ask, mut asked) = mpsc::unbounded_channel();
        let say = tx.clone();
        let news = Box::new(move || {
            let _ = say.send(Ev::News);
        });
        let work = pair_up(shows, link, self.way(), self.store.clone(), self.cfg.shown_name(), Person { ask, answer: said, news }, tx.clone(), turn);
        let t = spawn_local(async move {
            tokio::pin!(work);
            loop {
                tokio::select! {
                    done = &mut work => {
                        let _ = tx.send(Ev::Paired(turn, done));
                        return;
                    }
                    Some(q) = asked.recv() => {
                        let _ = tx.send(Ev::Ask(turn, q));
                    }
                }
            }
        });
        self.pair_task = Some(t.abort_handle());
    }

    // ---------- the recovery code, and old states ----------

    /// `CODE [lite-sync-server:ID?addresses]`: gets the group back from its server.
    async fn recover(&mut self, words: &str) {
        self.stop_pairing();
        let (code, line) = words.find("lite-sync-server:").map_or((words, ""), |i| words.split_at(i));
        let Some(paper) = Paper::read(code) else {
            self.pairing = Pairing::Failed { why: Trouble::Code };
            return;
        };
        if self.store.borrow_mut().use_paper(&paper) {
            // Nothing was lost but the browser's vault: the code opens its logins again.
            self.pairing = Pairing::Recovered;
            self.look();
            return;
        }
        self.pairing = Pairing::Joining;
        let (tx, turn, way, store, line) = (self.tx.clone(), self.turn, self.way(), self.store.clone(), line.to_string());
        let t = spawn_local(async move {
            let done = get_back(&paper, &line, &way, &store).await.map(|()| String::new());
            let _ = tx.send(Ev::Paired(turn, done));
        });
        self.pair_task = Some(t.abort_handle());
    }

    /// `ITEM YYYY-MM-DD`: the item as a server had it at the end of that day.
    fn bring_back(&mut self, words: &str) {
        let Some((item, at)) = words.split_once(' ').and_then(|(i, d)| Some((i.to_string(), end_of_day(d.trim())?))) else { return };
        let servers: Vec<Id> = self.peers.iter().filter(|(_, p)| p.server).map(|(id, _)| *id).collect();
        let Some(up) = self.up.as_ref().filter(|_| self.cfg.items.contains(&item) && !servers.is_empty() && self.restore != Restore::Busy) else {
            self.restore = Restore::Away;
            return;
        };
        self.restore = Restore::Busy;
        let (ep, way, store, tx) = (up.ep.clone(), self.way(), self.store.clone(), self.tx.clone());
        let lan: BTreeMap<Id, SocketAddr> = self.peers.iter().filter_map(|(id, p)| Some((*id, p.lan?))).collect();
        spawn_local(async move {
            let (mut r, mut t) = (Restore::Away, Touched::default());
            for id in servers {
                let about = store.borrow().about(&id);
                let known: Vec<SocketAddr> = lan.get(&id).copied().into_iter().chain(about.addrs.iter().filter_map(|a| a.parse().ok())).collect();
                let Some(to) = net::route_to_server(&ep, &way, &id, &known, &about.public, &about.relay).await else { continue };
                let Ok(blobs) = shop::as_it_was(&ep, to, &store, at).await else { continue };
                let done = store.borrow_mut().restore(&item, &blobs, now());
                match done {
                    Ok(Some(done)) => {
                        (r, t) = (Restore::Done, done);
                        break;
                    }
                    _ => r = Restore::Nothing,
                }
            }
            let _ = tx.send(Ev::Restored(r, t));
        });
    }

    // ---------- sign-ins, handed over once ----------

    fn cookies(&self) -> PathBuf {
        self.o.browser.join("qtwebengine/Cookies")
    }

    fn run_dir(&self) -> PathBuf {
        self.o.status.parent().map(PathBuf::from).unwrap_or_default()
    }

    fn stop_hand(&mut self) {
        self.hand_turn += 1;
        self.hand_answer = None;
        if let Some(t) = self.hand_task.take() {
            t.abort();
        }
        self.hand = Hand::None;
    }

    /// `ID site site ...`, or `ID *` for all of them: the person here chose, and said yes.
    fn hand_over(&mut self, words: &str) {
        let mut words = words.split_whitespace();
        let Some(id) = words.next().and_then(|i| i.parse::<Id>().ok()) else { return };
        let mut sites: BTreeSet<String> = words.map(String::from).collect();
        if let (true, Hand::Sites { sites: all }) = (sites.contains("*"), &self.hand) {
            sites = all.iter().cloned().collect();
        }
        self.stop_hand();
        let (Some(up), Some(p)) = (&self.up, self.peers.get(&id).filter(|p| !p.server)) else {
            self.hand = Hand::Failed { why: HandTrouble::Away };
            return;
        };
        if sites.is_empty() || sites.contains("*") {
            return;
        }
        let about = self.store.borrow().about(&id);
        let known: Vec<SocketAddr> = p.lan.into_iter().chain(about.addrs.iter().filter_map(|a| a.parse().ok())).collect();
        let to = net::route(&up.ep, &self.way(), &id, &known, &about.relay);
        let (ep, tx, turn, name) = (up.ep.clone(), self.tx.clone(), self.hand_turn, self.name_of(&id));
        let (door, cookies, run) = (self.o.ask_browser.clone(), self.cookies(), self.run_dir());
        self.hand = Hand::Waiting { to: name.clone() };
        let t = spawn_local(async move {
            let done = async {
                let to = to.ok_or(HandTrouble::Away)?;
                let fill = async || Jar::fill(&cookies, passing(&*door, &run).await, &sites, now());
                let count = fill().await.filter(|j| !j.is_empty()).ok_or(HandTrouble::Empty)?.len() as u32;
                let offer = Offer { sites: sites.iter().cloned().collect(), count };
                hand::give(&ep, to, offer, fill).await.map_err(|n| match n {
                    Not::Away => HandTrouble::Away,
                    Not::Relayed => HandTrouble::Relayed,
                    Not::Refused => HandTrouble::Refused,
                    Not::Failed => HandTrouble::Failed,
                })
            };
            let h = match done.await {
                Ok(count) => Hand::Sent { to: name, count },
                Err(why) => Hand::Failed { why },
            };
            let _ = tx.send(Ev::Hand(turn, h));
        });
        self.hand_task = Some(t.abort_handle());
    }

    /// Another computer of the group offers its sign-ins: one offer at a time.
    fn offered(&mut self, conn: Connection) {
        let id = net::id_of(&conn);
        if !self.peers.get(&id).is_some_and(|p| !p.server) || self.hand_task.is_some() {
            return conn.close(0u32.into(), b"");
        }
        self.stop_hand();
        let (tx, turn, from) = (self.tx.clone(), self.hand_turn, self.name_of(&id));
        let (door, cookies, run) = (self.o.ask_browser.clone(), self.cookies(), self.run_dir());
        let t = spawn_local(async move {
            let ask = async |o: Offer| {
                let (answer, said) = oneshot::channel();
                let _ = tx.send(Ev::Offered(turn, id, o, answer));
                if !said.await.unwrap_or(false) {
                    return false;
                }
                loop {
                    let (open, never) = (door("ping"), !jar::is_there(&cookies));
                    if !open && !never {
                        return true;
                    }
                    let _ = tx.send(Ev::HandWaits(turn, open, never));
                    sleep(Duration::from_secs(1)).await;
                }
            };
            let put = |j: Jar, sites: &BTreeSet<String>| {
                j.pour(&cookies, sites).map_err(|e| eprintln!("lite-sync: the browser's cookies: {e}")).ok()?;
                if !j.passing.is_empty() {
                    let at = run.join(jar::IN);
                    items::write(&at, &serde_json::to_vec(&j.passing).ok()?, 0o600).ok()?;
                    spawn_local(async move {
                        sleep(TEN_MINUTES).await;
                        let _ = std::fs::remove_file(at);
                    });
                }
                Some(j.len() as u32)
            };
            let h = match hand::take(&conn, ask, put).await {
                Ok(count) => Hand::Taken { from, count },
                Err(Not::Refused) => Hand::None,
                Err(Not::Away) => Hand::Failed { why: HandTrouble::Away },
                Err(Not::Relayed) => Hand::Failed { why: HandTrouble::Relayed },
                Err(Not::Failed) => Hand::Failed { why: HandTrouble::Failed },
            };
            let _ = tx.send(Ev::Hand(turn, h));
        });
        self.hand_task = Some(t.abort_handle());
    }

    // ---------- the settings page ----------

    fn name_of(&self, id: &Id) -> String {
        Some(self.store.borrow().about(id).name).filter(|n| !n.is_empty()).unwrap_or_else(|| id.to_string()[..8].to_string())
    }

    fn status(&self) -> Status {
        let store = self.store.borrow();
        let name_of = |id: &Id| self.name_of(id);
        let mut computers: Vec<Computer> = self
            .peers
            .iter()
            .filter(|(_, p)| !p.server)
            .map(|(id, p)| Computer { id: id.to_string(), name: name_of(id), state: p.state, last: store.met(id), relayed: p.relayed, items: store.about(id).items })
            .collect();
        computers.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
        let mut servers: Vec<Server> = self
            .peers
            .iter()
            .filter(|(_, p)| p.server)
            .map(|(id, p)| {
                let r = store.room(id);
                Server { id: id.to_string(), name: name_of(id), state: p.state, last: store.met(id), used: r.used, limit: r.limit, days: r.days, full: r.full, public: store.about(id).public }
            })
            .collect();
        servers.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
        let paper = status::Paper { made: store.papers().iter().map(|(_, at)| *at).max().unwrap_or(0), code: self.paper.as_ref().map(|(p, _)| p.shown()).unwrap_or_default() };
        let past = store.past().iter().rev().map(|k| Past { n: k.n, at: k.at, from: name_of(&k.from), item: k.doc.item.clone(), name: if browser::ITEMS.contains(&k.doc.item.as_str()) { String::new() } else { k.doc.name.clone() }, keys: past_keys(k), gone: k.gone });
        let relay_down = self.up.as_ref().is_some_and(|u| self.way().relayed() && u.since.elapsed() > Duration::from_secs(10) && !u.ep.home_relay_status().get().iter().any(|r| r.is_connected()));
        Status { name: self.cfg.shown_name(), items: self.cfg.items.iter().cloned().collect(), net: self.cfg.net, relay: self.cfg.relay.clone(), relay_down, computers, servers, paper, hand: self.hand.clone(), restore: self.restore, pairing: self.pairing.clone(), past: past.collect() }
    }

    /// Writes the state when it is new, and says so.
    fn show(&mut self) {
        let s = self.status();
        if self.shown.as_ref() == Some(&s) {
            return;
        }
        let text = serde_json::to_string(&s).unwrap_or_default();
        if let Err(e) = items::write(&self.o.status, text.as_bytes(), 0o600) {
            eprintln!("lite-sync: {}: {e}", self.o.status.display());
        }
        self.shown = Some(s);
        (self.o.told)();
    }
}

/// What the page may name of a replaced value: the keys of settings; of the browser's
/// only how many there are.
fn past_keys(k: &lite_sync_core::store::Kept) -> Vec<String> {
    let browser = browser::ITEMS.contains(&k.doc.item.as_str());
    k.values.iter().map(|(k, _)| if browser { String::new() } else { k.clone() }).collect()
}

/// 23:59:59 of `YYYY-MM-DD` here, in ms since 1970.
fn end_of_day(d: &str) -> Option<u64> {
    let mut p = d.splitn(3, '-').map(|n| n.parse::<i32>().ok());
    let (y, m, day) = (p.next()??, p.next()??, p.next()??);
    if !(2020..3000).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&day) {
        return None;
    }
    // SAFETY: a plain struct of numbers and a null pointer, filled in below.
    let mut t: libc::tm = unsafe { std::mem::zeroed() };
    (t.tm_year, t.tm_mon, t.tm_mday, t.tm_hour, t.tm_min, t.tm_sec, t.tm_isdst) = (y - 1900, m - 1, day, 23, 59, 59, -1);
    // SAFETY: `t` is ours and complete.
    let at = unsafe { libc::mktime(&mut t) };
    u64::try_from(at).ok().map(|s| s * 1000 + 999)
}

/// The cookies the running browser has in no file: it lays them down, they are read and
/// deleted. None when it does not run, or takes too long.
async fn passing(door: &dyn Fn(&str) -> bool, run: &std::path::Path) -> Vec<Passing> {
    let at = run.join(jar::OUT);
    let _ = std::fs::remove_file(&at);
    if !door("cookies") {
        return Vec::new();
    }
    for _ in 0..60 {
        if let Ok(b) = std::fs::read(&at) {
            let _ = std::fs::remove_file(&at);
            return serde_json::from_slice(&b).unwrap_or_default();
        }
        sleep(Duration::from_millis(50)).await;
    }
    Vec::new()
}

/// The new computer calls the server as the recovery code: at the addresses of `line`
/// (`lite-sync-server:ID?ADDRESS,ADDRESS`, as the server's `status` prints it), or
/// wherever one on this network answers the code.
async fn get_back(paper: &Paper, line: &str, way: &Way, store: &Rc<RefCell<Store>>) -> Result<(), Trouble> {
    let who = paper.identity();
    let ep = net::bind(&who.seed(), 0, &[], way, None).await.map_err(|e| {
        eprintln!("lite-sync: no network: {e}");
        Trouble::Lost
    })?;
    if way.relayed() {
        let _ = timeout(Duration::from_secs(4), ep.online()).await;
    }
    let mut servers = Vec::new();
    if let Some((id, at)) = line.trim().strip_prefix("lite-sync-server:").map(|l| l.split_once('?').unwrap_or((l, ""))) {
        let id: Id = id.parse().map_err(|_| Trouble::Code)?;
        for a in at.split(',').filter(|a| !a.is_empty()).take(16) {
            match a.parse::<SocketAddr>() {
                Ok(a) => servers.push((id, a)),
                Err(_) => {
                    let found = timeout(Duration::from_secs(5), tokio::net::lookup_host(a.to_string())).await;
                    servers.extend(found.ok().and_then(Result::ok).into_iter().flatten().take(4).map(|a| (id, a)));
                }
            }
        }
    }
    if let (true, Ok(lan)) = (servers.is_empty() && !way.quiet, Lan::open(way.loopback)) {
        servers = shop::look_for(&lan, &who.id(), net::port_of(&ep)).await;
    }
    let done = shop::recover(&ep, way, paper, &servers, store).await;
    let _ = timeout(Duration::from_secs(3), ep.close()).await;
    done
}

#[allow(clippy::too_many_arguments)]
async fn pair_up(shows: bool, link: Link, way: Way, store: Rc<RefCell<Store>>, name: String, person: Person, tx: mpsc::UnboundedSender<Ev>, turn: u64) -> Result<String, Trouble> {
    let code = link.code.clone();
    // Slow on purpose: not on the thread that answers the others.
    let keys = tokio::task::spawn_blocking(move || code.keys()).await.map_err(|_| Trouble::Lost)?;
    let lan = if way.relay_only || way.quiet { None } else { Lan::open(way.loopback).ok() };
    let seed = if shows { *keys.endpoint } else { random() };
    let ep = net::bind(&seed, 0, if shows { &[net::PAIR] } else { &[] }, &way, None).await.map_err(|e| {
        eprintln!("lite-sync: no network: {e}");
        Trouble::Lost
    })?;
    if way.relayed() {
        // Without it a code alone finds nobody outside this network.
        let _ = timeout(Duration::from_secs(4), ep.online()).await;
    }
    let done = if shows {
        let link = Link { addrs: net::addrs(&ep, &way), ..link };
        let _ = tx.send(Ev::Code(turn, link.text()));
        net::show(&ep, Rc::new(keys), &store, &name, person, lan.as_ref(), Duration::from_secs(CODE_LIVES)).await
    } else {
        net::join(&ep, &keys, &link, &way, &store, &name, person, lan.as_ref()).await
    };
    let _ = timeout(Duration::from_secs(3), ep.close()).await;
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_is_read_or_not() {
        let day = end_of_day("2026-12-23").unwrap();
        assert_eq!(end_of_day("2026-12-24").unwrap() - day, 86_400_000);
        for bad in ["", "2026-12", "2026-13-01", "yesterday", "2026-1-0", "1-1-1"] {
            assert_eq!(end_of_day(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_call_heard_twice_is_answered_once() {
        let at: SocketAddr = "127.0.0.1:4000".parse().unwrap();
        let mut p = Peer::default();
        // By multicast and by broadcast.
        assert!(p.called_from(at));
        assert!(!p.called_from(at));
        // Heard while an exchange runs: no second one after it.
        p.answered = None;
        p.calling = true;
        assert!(!p.called_from(at) && !p.called_from(at));
        assert!(!p.again && p.heard);
        // And not right after one.
        p.calling = false;
        p.met = Some(Instant::now());
        assert!(!p.called_from(at));
        p.met = Instant::now().checked_sub(Duration::from_secs(3));
        assert!(p.called_from(at));
    }
}
