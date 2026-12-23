//! What runs while sync is on. One thread, asleep nearly always: it wakes for a message,
//! a file that changed, a call on the network, a computer that connects, and once a
//! minute to notice that the machine slept or that it is time to look for who was away.
//!
//! With nobody paired there is no endpoint at all: only the message socket and the watch
//! on the files are open, and nothing is on the network.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use iroh::endpoint::Connection;
use iroh::{Endpoint, Watcher};
use lite_sync_core::config::{clean_name, clean_relay, Config, Net};
use lite_sync_core::crypto::random;
use lite_sync_core::id::Id;
use lite_sync_core::items::{self, Touched, ITEMS};
use lite_sync_core::pair::{Code, Link, CODE_LIVES};
use lite_sync_core::status::{Computer, Pairing, Past, State, Status, Trouble};
use lite_sync_core::store::{About, Store, Taken};
use tokio::sync::{mpsc, watch};
use tokio::task::{spawn_local, AbortHandle};
use tokio::time::{sleep, timeout, Instant};

use crate::lan::{self, Call, Lan};
use crate::net::{self, Fault, Gate, Person, Way, SYNC};
use crate::now;
use crate::watch::Watch;

pub struct Options {
    /// `~/.config/lite`
    pub config: PathBuf,
    /// `~/.local/share/lite/sync`
    pub data: PathBuf,
    /// Where the state for the settings page goes.
    pub status: PathBuf,
    /// Only this machine, for tests.
    pub loopback: bool,
    /// For tests with a relay of their own ([`Way::certificates`]).
    pub certificates: Option<iroh::tls::CaTlsConfig>,
    pub relay_only: bool,
    /// How often it looks around; a computer that was away is tried again every tenth
    /// time. A minute, but for tests.
    pub minute: Duration,
    /// Files were written: the apps are to read them.
    pub changed: Box<dyn Fn(Touched)>,
    /// The state for the settings page is new.
    pub told: Box<dyn Fn()>,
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
    Ask(u64, String, String),
    Paired(u64, Result<String, Trouble>),
    /// Everybody who could be told that this computer leaves was.
    Left,
}

#[derive(Default)]
struct Peer {
    state: State,
    relayed: bool,
    /// Where it called from, on this network.
    lan: Option<SocketAddr>,
    calling: bool,
    /// Something is new since the call under way began.
    again: bool,
    tasks: Vec<AbortHandle>,
    /// When it last went well, and when a call of its was last answered.
    met: Option<Instant>,
    answered: Option<Instant>,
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
    pairing: Pairing,
    pair_task: Option<AbortHandle>,
    answer: Option<watch::Sender<Option<bool>>>,
    /// The number of the pairing under way.
    turn: u64,
    called: Option<Instant>,
    leaving: bool,
    tx: mpsc::UnboundedSender<Ev>,
    shown: Option<Status>,
}

/// Runs until sync is switched off or `msgs` ends. Must run in a `LocalSet`.
pub async fn run(o: Options, mut msgs: mpsc::UnboundedReceiver<String>) -> std::io::Result<End> {
    let store = Rc::new(RefCell::new(Store::open(&o.data, &o.config)?));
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
    let mut s = Service { o, cfg, store, gate: Gate::default(), up: None, peers: BTreeMap::new(), pairing: Pairing::None, pair_task: None, answer: None, turn: 0, called: None, leaving: false, tx, shown: None };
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
        tokio::select! {
            m = msgs.recv() => match m {
                Some(m) => if let Some(end) = s.message(&m).await { break end },
                None => break End::Quit,
            },
            Some(e) = rx.recv() => s.event(e).await,
            _ = sleep(next), if s.up.is_some() => {
                minutes = minutes.wrapping_add(1);
                let slept = (now() as i64 - wall as i64) - clock.elapsed().as_millis() as i64;
                (wall, clock) = (now(), Instant::now());
                let round = now() / every;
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
    let _ = std::fs::remove_file(&s.o.status);
    (s.o.told)();
    Ok(end)
}

impl Service {
    fn way(&self) -> Way {
        Way { net: self.cfg.net, relay: self.cfg.relay.clone(), loopback: self.o.loopback, certificates: self.o.certificates.clone(), relay_only: self.o.relay_only }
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
        let others = self.store.borrow().others();
        self.peers.retain(|id, p| {
            let stays = others.contains(id);
            if !stays {
                // What is under way with one that is out stops here.
                p.tasks.drain(..).for_each(|t| t.abort());
            }
            stays
        });
        for id in &others {
            self.peers.entry(*id).or_default();
        }
        if others.is_empty() {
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
        let ep = match net::bind(&seed, port, Some(SYNC), &way, Some(&self.gate)).await {
            Ok(ep) => ep,
            Err(e) => return eprintln!("lite-sync: no network: {e}"),
        };
        // The same port next time: the others may know it, and firewalls too.
        if net::port_of(&ep) != port {
            let _ = items::write(&port_file, net::port_of(&ep).to_string().as_bytes(), 0o600);
        }
        let lan = if way.relay_only { None } else { Lan::open(way.loopback).map(Rc::new).map_err(|e| eprintln!("lite-sync: no calls on the local network: {e}")).ok() };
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
        for p in self.peers.values_mut() {
            p.tasks.drain(..).for_each(|t| t.abort());
            *p = Peer { state: if p.state == State::Busy { State::Away } else { p.state }, ..Peer::default() };
        }
        Some(up.ep)
    }

    /// Calls the others on the local network, after each of `secs`.
    fn call_out(&mut self, secs: &'static [u64]) {
        let Some(Up { ep, lan: Some(lan), .. }) = &self.up else { return };
        let Some(secret) = self.store.borrow().group().key().map(|k| *k.secret()) else { return };
        let (lan, call) = (lan.clone(), Call::new(self.store.borrow().id(), net::port_of(ep), false));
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
        if p.calling {
            p.again = true;
            return;
        }
        let about = self.store.borrow().about(&id);
        let known: Vec<SocketAddr> = p.lan.into_iter().chain(about.addrs.iter().filter_map(|a| a.parse().ok())).collect();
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

    async fn look_for_the_others(&mut self, all: bool) {
        let ids: Vec<Id> = self.peers.iter().filter(|(_, p)| all || p.state != State::Synced).map(|(id, _)| *id).collect();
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
        let about = About { name: self.cfg.shown_name(), items: self.cfg.items.iter().cloned().collect(), addrs, relay };
        self.store.borrow_mut().tell(&about, now())
    }

    /// Looks for changes made here.
    fn look(&mut self) -> bool {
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
            Ev::Came(conn) => {
                let id = net::id_of(&conn);
                let Some(p) = self.peers.get_mut(&id) else { return conn.close(1u32.into(), b"") };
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
            Ev::Ask(turn, name, number) => {
                if turn == self.turn {
                    self.pairing = Pairing::Compare { name, number, said: false };
                }
            }
            Ev::Paired(turn, done) => {
                // Also after a failure: it may have ended with a new key.
                if done == Err(Trouble::Removed) {
                    self.close_all();
                }
                if turn == self.turn {
                    self.pair_task = None;
                    self.answer = None;
                    self.pairing = match done {
                        Ok(name) => Pairing::Done { name },
                        Err(why) => Pairing::Failed { why },
                    };
                }
                self.look();
                self.refresh().await;
                self.push(None);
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
        let call = store.group().keys().find_map(|k| lan::read(k.secret(), b, from));
        let me = store.id();
        drop(store);
        let Some((c, at)) = call.filter(|(c, _)| c.id != me) else { return };
        let Some(p) = self.peers.get_mut(&c.id) else { return };
        p.lan = Some(at);
        // A call repeated by somebody else leads here too, but not more than this often.
        let lately = |t: Option<Instant>| t.is_some_and(|t| t.elapsed() < Duration::from_secs(2));
        if !lately(p.answered) && !lately(p.met) {
            p.answered = Some(Instant::now());
            self.dial(c.id);
        }
    }

    async fn met(&mut self, id: Id, called: bool, done: Result<(Taken, bool), Fault>) {
        let Some(p) = self.peers.get_mut(&id) else { return };
        if called {
            p.calling = false;
        }
        let again = called && std::mem::take(&mut p.again);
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
            Err(Fault::Removed) => {
                self.start_anew().await;
                self.pairing = Pairing::Failed { why: Trouble::Removed };
                return;
            }
            Err(f) => {
                if let Fault::Refused(r) = f {
                    eprintln!("lite-sync: refused what {id:?} sent: {r}");
                }
                let known = p.met.is_some_and(|m| m.elapsed() < Duration::from_secs(20));
                p.state = match f {
                    Fault::Unknown => State::Refused,
                    _ if known => State::Synced,
                    _ => State::Away,
                };
                if called && !known {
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
        if let Err(e) = self.store.borrow_mut().reset() {
            eprintln!("lite-sync: {e}");
        }
        self.refresh().await;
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
            "pair" => self.pair(None),
            "join" => match Link::read(rest) {
                Some(l) => self.pair(Some(l)),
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
                if let Some(id) = rest.parse::<Id>().ok().filter(|id| self.peers.contains_key(id)) {
                    self.store.borrow_mut().remove(id, now());
                    self.refresh().await;
                    self.push(None);
                }
            }
            "leave" => {
                if !self.peers.is_empty() && !self.leaving {
                    self.leaving = true;
                    self.store.borrow_mut().leave();
                    self.dial_all();
                    let tx = self.tx.clone();
                    spawn_local(async move {
                        sleep(Duration::from_secs(4)).await;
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
            "now" => {
                self.look();
                self.call_out(&[0]);
                self.dial_all();
            }
            // The page opened: it wants the state again.
            "status" => self.shown = None,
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
    fn pair(&mut self, link: Option<Link>) {
        self.stop_pairing();
        let shows = link.is_none();
        let link = link.unwrap_or_else(|| Link { code: Code::new(), addrs: Vec::new() });
        self.pairing = if shows { Pairing::Code { code: link.code.shown(), link: link.text(), until: now() + CODE_LIVES * 1000 } } else { Pairing::Joining };
        let (answer, said) = watch::channel(None);
        self.answer = Some(answer);
        let (tx, turn) = (self.tx.clone(), self.turn);
        let (ask, mut asked) = mpsc::unbounded_channel();
        let work = pair_up(shows, link, self.way(), self.store.clone(), self.cfg.shown_name(), Person { ask, answer: said }, tx.clone(), turn);
        let t = spawn_local(async move {
            tokio::pin!(work);
            loop {
                tokio::select! {
                    done = &mut work => {
                        let _ = tx.send(Ev::Paired(turn, done));
                        return;
                    }
                    Some((name, number)) = asked.recv() => {
                        let _ = tx.send(Ev::Ask(turn, name, number));
                    }
                }
            }
        });
        self.pair_task = Some(t.abort_handle());
    }

    // ---------- the settings page ----------

    fn status(&self) -> Status {
        let store = self.store.borrow();
        let name_of = |id: &Id| Some(store.about(id).name).filter(|n| !n.is_empty()).unwrap_or_else(|| id.to_string()[..8].to_string());
        let mut computers: Vec<Computer> = self
            .peers
            .iter()
            .map(|(id, p)| Computer { id: id.to_string(), name: name_of(id), state: p.state, last: store.met(id), relayed: p.relayed, items: store.about(id).items })
            .collect();
        computers.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
        let past = store.past().iter().rev().map(|k| Past { n: k.n, at: k.at, from: name_of(&k.from), item: k.doc.item.clone(), name: k.doc.name.clone(), keys: k.values.iter().map(|(k, _)| k.clone()).collect(), gone: k.gone });
        let relay_down = self.up.as_ref().is_some_and(|u| self.way().relayed() && u.since.elapsed() > Duration::from_secs(10) && !u.ep.home_relay_status().get().iter().any(|r| r.is_connected()));
        Status { name: self.cfg.shown_name(), items: self.cfg.items.iter().cloned().collect(), net: self.cfg.net, relay: self.cfg.relay.clone(), relay_down, computers, pairing: self.pairing.clone(), past: past.collect() }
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

#[allow(clippy::too_many_arguments)]
async fn pair_up(shows: bool, link: Link, way: Way, store: Rc<RefCell<Store>>, name: String, person: Person, tx: mpsc::UnboundedSender<Ev>, turn: u64) -> Result<String, Trouble> {
    let code = link.code.clone();
    // Slow on purpose: not on the thread that answers the others.
    let keys = tokio::task::spawn_blocking(move || code.keys()).await.map_err(|_| Trouble::Lost)?;
    let lan = if way.relay_only { None } else { Lan::open(way.loopback).ok() };
    let seed = if shows { *keys.endpoint } else { random() };
    let ep = net::bind(&seed, 0, shows.then_some(net::PAIR), &way, None).await.map_err(|e| {
        eprintln!("lite-sync: no network: {e}");
        Trouble::Lost
    })?;
    if way.relayed() {
        // Without it a code alone finds nobody outside this network.
        let _ = timeout(Duration::from_secs(4), ep.online()).await;
    }
    let done = if shows {
        let link = Link { addrs: net::addrs(&ep, &way), code: link.code };
        let _ = tx.send(Ev::Code(turn, link.text()));
        net::show(&ep, Rc::new(keys), &store, &name, person, lan.as_ref(), Duration::from_secs(CODE_LIVES)).await
    } else {
        net::join(&ep, &keys, &link.addrs, &way, &store, &name, person, lan.as_ref()).await
    };
    let _ = timeout(Duration::from_secs(3), ep.close()).await;
    done
}
