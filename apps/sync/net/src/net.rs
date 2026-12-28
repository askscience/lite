//! The endpoint, one exchange between two computers of a group, and the two sides of a
//! pairing.
//!
//! No connection is held: iroh keeps one alive with a packet every five seconds, and a
//! settings file changes a few times a day. Two computers connect when there is
//! something to say, say it, and close.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use iroh::endpoint::{presets, AfterHandshakeOutcome, BindOpts, Connection, ConnectionError, EndpointHooks, NetReportConfig, PortmapperConfig, RecvStream, SendStream};
use iroh::tls::CaTlsConfig;
use iroh::{Endpoint, EndpointAddr, PublicKey, RelayMode, RelayUrl, SecretKey, TransportAddr};
use lite_sync_core::config::Net;
use lite_sync_core::crypto::{decode, encode, random, Refused};
use lite_sync_core::id::Id;
use lite_sync_core::group::Op;
use lite_sync_core::pair::{self, Card, Host, Keys, Knock, Link, Meeting, Say, Welcome};
use lite_sync_core::status::Trouble;
use lite_sync_core::store::{Store, Taken, BLOBS_MAX, HELLO_MAX, OFFER_MAX, SEALED_MAX, TOTAL_MAX};
use tokio::sync::{mpsc, watch};
use tokio::time::{sleep, sleep_until, timeout, Instant};

use crate::lan::{self, Call, Lan};
use crate::now;

pub const SYNC: &[u8] = b"lite/sync/1";
pub const PAIR: &[u8] = b"lite/pair/1";

/// Why a connection was closed, for the other side.
pub(crate) mod code {
    pub const DONE: u32 = 0;
    /// Not in the group, as far as this computer knows.
    pub const STRANGER: u32 = 1;
    /// Was in the group and is not any more.
    pub const REMOVED: u32 = 2;
    pub const WRONG: u32 = 3;
    pub const NO: u32 = 4;
    pub const GROUPS: u32 = 5;
    pub const BAD: u32 = 6;
    pub const USED: u32 = 7;
    /// Has heard that it is out.
    pub const TOLD: u32 = 8;
}

/// Which ways the endpoint may take.
#[derive(Clone, Debug, Default)]
pub struct Way {
    pub net: Net,
    pub relay: String,
    /// The one address to listen on; all of them without it.
    pub bind: Option<IpAddr>,
    /// For tests: only 127.0.0.1, and no other computer is ever contacted.
    pub loopback: bool,
    /// For tests with a relay of their own on this machine: how its made-up certificate
    /// is checked. `None`: as always, against the known authorities.
    pub certificates: Option<CaTlsConfig>,
    /// For tests: as if the two were on networks that do not reach each other.
    pub relay_only: bool,
    /// For tests: as if no call on the local network got through.
    pub quiet: bool,
}

impl Way {
    fn mode(&self) -> RelayMode {
        match (self.net, self.relay.parse::<RelayUrl>()) {
            (Net::Public, _) => RelayMode::Default,
            (Net::Own, Ok(url)) => RelayMode::custom([url]),
            _ => RelayMode::Disabled,
        }
    }

    pub fn relays(&self) -> Vec<RelayUrl> {
        self.mode().relay_map().urls()
    }

    pub fn relayed(&self) -> bool {
        !self.relays().is_empty()
    }
}

/// Who may connect, asked before a single byte of ours goes over the connection.
#[derive(Clone, Debug, Default)]
pub struct Gate(Arc<Mutex<(BTreeSet<Id>, BTreeSet<Id>)>>);

/// How long a computer that goes, or sends one away, tries to tell. Not longer: it may be
/// off, and with nobody else paired the endpoint goes with it.
pub const FAREWELL: Duration = Duration::from_secs(4);

impl Gate {
    pub fn set(&self, store: &Store) {
        let r = store.group().roster();
        // Who is out and has not heard may come in, for that word alone ([`part`]). The
        // servers are let through because this gate also sees the calls that go out; one
        // that calls by itself is turned away by the service.
        let come_in = r.members.into_keys().chain(r.servers).chain(store.untold()).collect();
        self.set_to(come_in, r.removed);
    }

    /// Who may come in, and who hears that it was removed.
    pub fn set_to(&self, come_in: BTreeSet<Id>, removed: BTreeSet<Id>) {
        *self.0.lock().expect("no panic inside") = (come_in, removed);
    }

    fn refuses(&self, id: &Id) -> Option<u32> {
        let g = self.0.lock().expect("no panic inside");
        match (g.0.contains(id), g.1.contains(id)) {
            (true, _) => None,
            (_, true) => Some(code::REMOVED),
            _ => Some(code::STRANGER),
        }
    }
}

impl EndpointHooks for Gate {
    fn after_handshake<'a>(&'a self, conn: &'a Connection) -> impl std::future::Future<Output = AfterHandshakeOutcome> + Send + 'a {
        let no = self.refuses(&id_of(conn));
        async move {
            match no {
                None => AfterHandshakeOutcome::Accept,
                Some(c) => AfterHandshakeOutcome::Reject { error_code: c.into(), reason: Vec::new() },
            }
        }
    }
}

pub fn id_of(c: &Connection) -> Id {
    Id(*c.remote_id().as_bytes())
}

/// Binds an endpoint with the key `seed`. `port` is taken when it is free.
pub async fn bind(seed: &[u8; 32], port: u16, alpns: &[&[u8]], way: &Way, gate: Option<&Gate>) -> Result<Endpoint, String> {
    let make = |port: u16| -> Result<iroh::endpoint::Builder, String> {
        let relayed = way.relayed();
        let mut b = Endpoint::builder(presets::Minimal)
            .secret_key(SecretKey::from_bytes(seed))
            .alpns(alpns.iter().map(|a| a.to_vec()).collect())
            .relay_mode(way.mode())
            .portmapper_config(PortmapperConfig::Disabled)
            // Without a relay there is nobody to ask how the network looks from outside.
            .net_report_config(if relayed { NetReportConfig::default() } else { NetReportConfig::minimal() })
            .max_tls_tickets(8);
        if let Some(g) = gate {
            b = b.hooks(g.clone());
        }
        if let Some(c) = &way.certificates {
            b = b.ca_tls_config(c.clone());
        }
        b = b.clear_ip_transports();
        if way.relay_only {
            return Ok(b);
        }
        if way.loopback {
            b.bind_addr((Ipv4Addr::LOCALHOST, port))
        } else if let Some(ip) = way.bind {
            b.bind_addr((ip, port))
        } else {
            b.bind_addr((Ipv4Addr::UNSPECIFIED, port)).and_then(|b| b.bind_addr_with_opts((Ipv6Addr::UNSPECIFIED, port), BindOpts::default().set_is_required(false)))
        }
        .map_err(|e| e.to_string())
    };
    if port != 0 {
        if let Ok(ep) = make(port)?.bind().await {
            return Ok(ep);
        }
    }
    make(0)?.bind().await.map_err(|e| e.to_string())
}

pub fn port_of(ep: &Endpoint) -> u16 {
    let all = ep.bound_sockets();
    all.iter().find(|a| a.is_ipv4()).or(all.first()).map_or(0, |a| a.port())
}

/// Where this endpoint can be reached, nearest first.
pub fn addrs(ep: &Endpoint, way: &Way) -> Vec<SocketAddr> {
    if way.loopback {
        return vec![(Ipv4Addr::LOCALHOST, port_of(ep)).into()];
    }
    let far = |a: &SocketAddr| match a.ip() {
        IpAddr::V4(i) => !i.is_private(),
        IpAddr::V6(_) => true,
    };
    let link_local = |a: &SocketAddr| matches!(a.ip(), IpAddr::V6(i) if i.segments()[0] & 0xffc0 == 0xfe80);
    let mut v: Vec<SocketAddr> = ep.addr().ip_addrs().filter(|a| !a.ip().is_loopback() && !link_local(a)).copied().collect();
    v.sort_by_key(|a| (far(a), *a));
    v.truncate(8);
    v
}

/// Whether `a` is on a network this computer (at `mine`) is on too: with "local network
/// only" nothing is sent anywhere else.
fn near(a: &SocketAddr, mine: &[SocketAddr]) -> bool {
    let carrier = |i: &Ipv4Addr| i.octets()[0] == 100 && i.octets()[1] & 0xc0 == 64;
    mine.iter().any(|m| match (a.ip(), m.ip()) {
        // A private VPN hands out these.
        (IpAddr::V4(x), IpAddr::V4(y)) if carrier(&x) && carrier(&y) => true,
        (IpAddr::V4(x), IpAddr::V4(y)) => (x.is_private() || x.is_link_local() || x.is_loopback()) && x.octets()[..3] == y.octets()[..3],
        (IpAddr::V6(x), IpAddr::V6(y)) => x.segments()[..4] == y.segments()[..4],
        _ => false,
    })
}

/// The ways to a computer: `known` addresses the choice of the user allows, and relays.
/// A relay the other one names counts only when it is one of the user's.
pub fn route(ep: &Endpoint, way: &Way, to: &Id, known: &[SocketAddr], relay: &str) -> Option<EndpointAddr> {
    let mine = addrs(ep, way);
    let relays = way.relays();
    let mut a = EndpointAddr::new(PublicKey::from_bytes(&to.0).ok()?);
    for k in known.iter().take(16) {
        let allowed = if way.loopback { k.ip().is_loopback() } else { way.relayed() || near(k, &mine) };
        if allowed {
            a = a.with_ip_addr(*k);
        }
    }
    let theirs = relay.parse::<RelayUrl>().ok().filter(|r| relays.contains(r));
    for r in theirs.map_or(relays, |r| vec![r]) {
        a = a.with_relay_url(r);
    }
    (!a.addrs.is_empty()).then_some(a)
}

/// The ways to a server: as to a computer, and to the addresses its owner wrote down for
/// the world (`public`, by name or number), whatever is chosen for the others: whoever
/// runs a server on the internet wants to reach it there.
pub async fn route_to_server(ep: &Endpoint, way: &Way, to: &Id, known: &[SocketAddr], public: &[String], relay: &str) -> Option<EndpointAddr> {
    let mut a = route(ep, way, to, known, relay).or_else(|| Some(EndpointAddr::new(PublicKey::from_bytes(&to.0).ok()?)))?;
    for p in public.iter().take(4) {
        let found = match p.parse::<SocketAddr>() {
            Ok(at) => vec![at],
            Err(_) if way.loopback => Vec::new(),
            Err(_) => timeout(Duration::from_secs(5), tokio::net::lookup_host(p.clone())).await.ok().and_then(Result::ok).map(|l| l.take(4).collect()).unwrap_or_default(),
        };
        for at in found.into_iter().filter(|at| at.ip().is_loopback() == way.loopback) {
            a = a.with_ip_addr(at);
        }
    }
    (!a.addrs.is_empty()).then_some(a)
}

// ---------- frames ----------

pub async fn send(tx: &mut SendStream, b: &[u8]) -> Result<(), Fault> {
    tx.write_all(&(b.len() as u32).to_le_bytes()).await.map_err(|_| Fault::Lost)?;
    tx.write_all(b).await.map_err(|_| Fault::Lost)
}

/// The next message, never more than `max` bytes: a larger one is refused by its length.
pub async fn recv(rx: &mut RecvStream, max: usize) -> Result<Vec<u8>, Fault> {
    let mut len = [0; 4];
    rx.read_exact(&mut len).await.map_err(|_| Fault::Lost)?;
    let len = u32::from_le_bytes(len) as usize;
    if len > max {
        return Err(Fault::Refused(Refused::Malformed));
    }
    let mut b = vec![0; len];
    rx.read_exact(&mut b).await.map_err(|_| Fault::Lost)?;
    Ok(b)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// No way there, or gone half way.
    Lost,
    /// The other one says this computer is not in the group.
    Unknown,
    /// This computer was removed from the group.
    Removed,
    /// It said something it should not.
    Refused(Refused),
    /// The server is no server of the group any more.
    Gone,
}

/// What the other side closed with.
pub fn closed_with(conn: &Connection) -> Option<u32> {
    match conn.close_reason()? {
        ConnectionError::ApplicationClosed(c) => u32::try_from(c.error_code.into_inner()).ok(),
        _ => None,
    }
}

fn fault(conn: &Connection, f: Fault) -> Fault {
    match (f, closed_with(conn)) {
        (Fault::Lost, Some(code::STRANGER)) => Fault::Unknown,
        (Fault::Lost, Some(code::REMOVED)) => Fault::Removed,
        (f, _) => f,
    }
}

// ---------- an exchange ----------

/// Connects to a computer of the group and exchanges everything new, both ways.
/// Whether it went through a relay is told too.
pub async fn meet(ep: &Endpoint, to: EndpointAddr, store: &Rc<RefCell<Store>>, shared: &BTreeSet<String>) -> Result<(Taken, bool), Fault> {
    let conn = timeout(Duration::from_secs(15), ep.connect(to, SYNC)).await.map_err(|_| Fault::Lost)?.map_err(|_| Fault::Lost)?;
    exchange(&conn, store, shared, true).await
}

/// One exchange over a connection the gate let in.
pub async fn exchange(conn: &Connection, store: &Rc<RefCell<Store>>, shared: &BTreeSet<String>, opened: bool) -> Result<(Taken, bool), Fault> {
    let peer = id_of(conn);
    let done = timeout(Duration::from_secs(60), talk(conn, &peer, store, shared, opened)).await.unwrap_or(Err(Fault::Lost));
    let relayed = conn.paths().iter().any(|p| p.is_selected() && p.is_relay());
    let done = done.map_err(|f| fault(conn, f));
    let left = store.borrow().group().left(&store.borrow().id());
    let why = match done {
        Err(Fault::Removed) if !left => code::TOLD,
        Err(Fault::Refused(Refused::Stranger)) if store.borrow().was_removed(&peer) => code::REMOVED,
        Err(Fault::Refused(Refused::Stranger)) => code::STRANGER,
        Err(Fault::Refused(_)) => code::BAD,
        _ => code::DONE,
    };
    if (done == Err(Fault::Removed) && left) || (done.is_ok() && !opened) {
        // The other one closes: it has the last word, or has yet to read that this
        // computer left.
        let _ = timeout(Duration::from_secs(5), conn.closed()).await;
    }
    conn.close(why.into(), b"");
    done.map(|t| (t, relayed))
}

/// Tells a computer that is out that it is: `words` ([`Store::farewell`]) and nothing
/// else, and nothing is heard from it but that it knows now. True when it does.
pub async fn part(conn: &Connection, words: &[u8], opened: bool) -> bool {
    let told = async {
        let (mut tx, _rx) = if opened { conn.open_bi().await } else { conn.accept_bi().await }.map_err(|_| Fault::Lost)?;
        // It may have heard, and closed, before the last byte was sent.
        let _ = send(&mut tx, words).await;
        conn.closed().await;
        Ok::<_, Fault>(())
    };
    let _ = timeout(Duration::from_secs(5), told).await;
    let told = closed_with(conn) == Some(code::TOLD);
    conn.close(code::REMOVED.into(), b"");
    told
}

/// Goes to `to` for that; a server listens for another protocol.
pub async fn go_and_part(ep: &Endpoint, to: EndpointAddr, words: &[u8], server: bool) -> bool {
    match ep.connect(to, if server { crate::shop::STORE } else { SYNC }).await {
        Ok(conn) => part(&conn, words, true).await,
        Err(_) => false,
    }
}

async fn talk(conn: &Connection, peer: &Id, store: &Rc<RefCell<Store>>, shared: &BTreeSet<String>, opened: bool) -> Result<Taken, Fault> {
    let refused = |r: Refused| if r == Refused::Group { Fault::Removed } else { Fault::Refused(r) };
    let (mut tx, mut rx) = if opened { conn.open_bi().await } else { conn.accept_bi().await }.map_err(|_| Fault::Lost)?;
    // Both speak and listen at once, so neither waits for the other to read.
    let hello = store.borrow().hello();
    let ((), theirs) = tokio::try_join!(send(&mut tx, &hello), recv(&mut rx, HELLO_MAX))?;
    store.borrow_mut().take_hello(peer, &theirs, now()).map_err(refused)?;

    let offer = store.borrow().offer(peer, shared);
    let ((), theirs) = tokio::try_join!(send(&mut tx, &offer), recv(&mut rx, OFFER_MAX))?;
    let offer = store.borrow_mut().take_offer(peer, &theirs).map_err(refused)?;

    let blobs = store.borrow_mut().blobs(&offer, shared);
    let more = store.borrow().more() && !blobs.is_empty();
    let give = async {
        for b in &blobs {
            send(&mut tx, b).await?;
        }
        send(&mut tx, &[]).await
    };
    let get = async {
        let (mut got, mut total) = (Vec::new(), 0);
        loop {
            let b = recv(&mut rx, SEALED_MAX).await?;
            if b.is_empty() {
                return Ok(got);
            }
            total += b.len();
            if got.len() == BLOBS_MAX || total > TOTAL_MAX {
                return Err(Fault::Refused(Refused::Malformed));
            }
            got.push(b);
        }
    };
    let ((), got) = tokio::try_join!(give, get)?;
    let mut taken = store.borrow_mut().take(&got, shared, now()).map_err(refused)?;
    taken.more = more;
    // The one that called says it is done, then the other: who has both words closes.
    if opened {
        send(&mut tx, &[1]).await?;
        recv(&mut rx, 1).await?;
    } else {
        recv(&mut rx, 1).await?;
        send(&mut tx, &[1]).await?;
    }
    Ok(taken)
}

// ---------- pairing ----------

/// What the person is asked: is the number the same there?
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub name: String,
    pub number: String,
    /// The other one is a server: it will keep documents, not read them.
    pub server: bool,
}

/// How a pairing and the person at the screen talk.
pub struct Person {
    pub ask: mpsc::UnboundedSender<Question>,
    pub answer: watch::Receiver<Option<bool>>,
    /// The group or this computer's key is another now, before anybody was asked.
    pub news: Box<dyn Fn()>,
}

pub(crate) const KNOCK_MAX: usize = 1024;

pub fn exported(conn: &Connection) -> Result<[u8; 32], Fault> {
    let mut b = [0; 32];
    conn.export_keying_material(&mut b, b"lite-sync pairing", b"").map_err(|_| Fault::Lost)?;
    Ok(b)
}

fn trouble(conn: &Connection, f: Fault) -> Trouble {
    match closed_with(conn) {
        Some(code::NO) => Trouble::Refused,
        Some(code::GROUPS) => Trouble::Groups,
        Some(code::REMOVED) => Trouble::Removed,
        Some(code::USED) => Trouble::Expired,
        Some(code::WRONG) => Trouble::Unfound,
        _ if f == Fault::Removed => Trouble::Removed,
        _ => Trouble::Lost,
    }
}

/// What the other one knew of this computer's group and it did not.
fn take_news(store: &Rc<RefCell<Store>>, ops: &[Op], person: &Person) -> Result<(), Fault> {
    store.borrow_mut().take_news(ops, now()).map_err(Fault::Refused)?;
    (person.news)();
    Ok(())
}

pub struct Guest {
    pub conn: Connection,
    pub tx: SendStream,
    pub rx: RecvStream,
    pub knock: Knock,
    pub bind: [u8; 32],
}

/// Waits at `ep` (the endpoint whose key comes out of the code) for the first computer
/// that knows the code. After that it is used up: whoever else has it comes too late.
pub async fn guest(ep: &Endpoint, keys: &Rc<Keys>, lan: Option<&Lan>, lives: Duration) -> Result<Guest, Trouble> {
    let end = Instant::now() + lives;
    let me = Id(*ep.id().as_bytes());
    let port = port_of(ep);
    let (found, mut finds) = mpsc::channel::<Option<Guest>>(4);
    let wrong = Rc::new(Cell::new(0u32));
    let open = Rc::new(Cell::new(0u32));
    loop {
        let heard = async {
            match lan {
                Some(l) => l.heard().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = sleep_until(end) => return Err(Trouble::Expired),
            (b, from) = heard => {
                if lan::read(&keys.beacon, &b, from).is_some_and(|(c, _)| c.id == me && c.ask) {
                    if let Some(l) = lan {
                        l.call(&keys.beacon, Call::new(me, port, false)).await;
                    }
                }
            }
            got = finds.recv() => match got.flatten() {
                Some(g) => return Ok(g),
                // Too many wrong ones.
                None => return Err(Trouble::Expired),
            },
            incoming = ep.accept() => {
                let Some(incoming) = incoming else { return Err(Trouble::Lost) };
                if open.get() >= 16 {
                    incoming.refuse();
                    continue;
                }
                open.set(open.get() + 1);
                let (keys, found, wrong, open) = (keys.clone(), found.clone(), wrong.clone(), open.clone());
                tokio::task::spawn_local(async move {
                    let _ = timeout(Duration::from_secs(10), async {
                        let Ok(conn) = incoming.await else { return };
                        let Ok(bind) = exported(&conn) else { return };
                        let Ok((tx, mut rx)) = conn.accept_bi().await else { return };
                        let Ok(b) = recv(&mut rx, KNOCK_MAX).await else { return };
                        match decode::<Knock>(&b).and_then(|k| pair::check_knock(&keys, &k, &bind).map(|()| k)) {
                            Ok(knock) => {
                                let _ = found.send(Some(Guest { conn, tx, rx, knock, bind })).await;
                            }
                            Err(_) => {
                                conn.close(code::WRONG.into(), b"");
                                wrong.set(wrong.get() + 1);
                                if wrong.get() >= pair::TRIES {
                                    let _ = found.send(None).await;
                                }
                            }
                        }
                    })
                    .await;
                    open.set(open.get() - 1);
                });
            }
        }
    }
}

/// Shows a code: sees the pairing with the first computer that knows it through. Returns
/// the other's name.
pub async fn show(ep: &Endpoint, keys: Rc<Keys>, store: &Rc<RefCell<Store>>, name: &str, mut person: Person, lan: Option<&Lan>, lives: Duration) -> Result<String, Trouble> {
    let Guest { conn, mut tx, mut rx, mut knock, bind } = guest(ep, &keys, lan, lives).await?;
    let run = async {
        // Each may have news for the other once; then the cards are what they are.
        let (mut told, mut heard) = (false, false);
        let (meeting, mine, theirs) = loop {
            let news = store.borrow().news_for(knock.card()).filter(|_| !told);
            if let Some(n) = news {
                told = true;
                send(&mut tx, &encode(&Say::<Welcome>::News(n))).await?;
                let was = knock.card().id;
                knock = decode(&recv(&mut rx, KNOCK_MAX).await?).map_err(Fault::Refused)?;
                pair::check_knock(&keys, &knock, &bind).map_err(Fault::Refused)?;
                store.borrow_mut().told(&was);
            }
            let mine = Id(random());
            let (w, meeting) = {
                let s = store.borrow();
                pair::welcome(&keys, s.who(), s.card(name), knock.clone(), bind, &mine, false)
            };
            send(&mut tx, &encode(&Say::It(w))).await?;
            match decode::<Say<Id>>(&recv(&mut rx, HELLO_MAX).await?).map_err(Fault::Refused)? {
                Say::It(theirs) => break (meeting, mine, theirs),
                Say::News(n) if !heard => {
                    heard = true;
                    take_news(store, &n, &person)?;
                }
                Say::News(_) | Say::Serve(_) => return Err(Fault::Refused(Refused::Malformed)),
            }
        };
        if meeting.host().is_none() {
            conn.close(code::GROUPS.into(), b"");
            return Ok(Err(Trouble::Groups));
        }
        send(&mut tx, &encode(&mine)).await?;
        let number = pair::number(&meeting, &theirs, &mine);
        agree(&conn, &mut tx, &mut rx, store, meeting, Host::Shows, number, &mut person).await
    };
    let done = run.await;
    finish(&conn, done)
}

/// Goes to the computer that shows a code.
pub async fn join(ep: &Endpoint, keys: &Keys, link: &Link, way: &Way, store: &Rc<RefCell<Store>>, name: &str, mut person: Person, lan: Option<&Lan>) -> Result<String, Trouble> {
    let there = Id(*SecretKey::from_bytes(&keys.endpoint).public().as_bytes());
    let conn = find(ep, PAIR, keys, &there, link, way, lan).await.ok_or(Trouble::Unfound)?;
    let run = async {
        let bind = exported(&conn)?;
        let (mut tx, mut rx) = conn.open_bi().await.map_err(|_| Fault::Lost)?;
        let new_knock = || {
            let s = store.borrow();
            pair::knock(keys, s.who(), s.card(name), &bind)
        };
        let mut knock = new_knock();
        send(&mut tx, &encode(&knock)).await?;
        // As in `show`; `told` is whom.
        let (mut told, mut heard) = (None, false);
        let meeting = loop {
            let (w, server) = match decode::<Say<Welcome>>(&recv(&mut rx, HELLO_MAX).await?).map_err(Fault::Refused)? {
                Say::It(w) => (w, false),
                Say::Serve(w) => (w, true),
                Say::News(n) if !heard => {
                    heard = true;
                    take_news(store, &n, &person)?;
                    knock = new_knock();
                    send(&mut tx, &encode(&knock)).await?;
                    continue;
                }
                Say::News(_) => return Err(Fault::Refused(Refused::Malformed)),
            };
            let meeting = pair::check_welcome(keys, knock.clone(), w, bind, server).map_err(Fault::Refused)?;
            if let Some(id) = &told {
                store.borrow_mut().told(id);
            }
            let news = store.borrow().news_for(&meeting.other).filter(|_| told.is_none());
            match news {
                Some(n) => {
                    told = Some(meeting.other.id);
                    send(&mut tx, &encode(&Say::<Id>::News(n))).await?;
                }
                None => break meeting,
            }
        };
        let mine = Id(random());
        send(&mut tx, &encode(&Say::It(mine))).await?;
        if meeting.host().is_none() {
            return Ok(Err(Trouble::Groups));
        }
        let theirs: Id = decode(&recv(&mut rx, 64).await?).map_err(Fault::Refused)?;
        pair::check_drawn(&meeting, &theirs).map_err(Fault::Refused)?;
        let number = pair::number(&meeting, &mine, &theirs);
        let server = meeting.server.then_some(meeting.other.id);
        // It listens for its computers where it showed the code.
        let at = came_from(&conn);
        let done = agree(&conn, &mut tx, &mut rx, store, meeting, Host::Given, number, &mut person).await?;
        if let (Some(id), Ok(_)) = (server, &done) {
            let at: Vec<String> = at.iter().map(|a| a.to_string()).collect();
            store.borrow_mut().place(id, &at, &link.public, now());
        }
        Ok(done)
    };
    let done = run.await;
    finish(&conn, done)
}

/// The address the other end is at, when nothing is in between.
fn came_from(conn: &Connection) -> Option<SocketAddr> {
    let paths = conn.paths();
    let mut direct = paths.iter().filter_map(|p| match p.remote_addr() {
        TransportAddr::Ip(a) => Some((p.is_selected(), *a)),
        _ => None,
    });
    let first = direct.next()?;
    Some(if first.0 { first } else { direct.find(|d| d.0).unwrap_or(first) }.1)
}

pub(crate) fn finish(conn: &Connection, done: Result<Result<String, Trouble>, Fault>) -> Result<String, Trouble> {
    let done = done.unwrap_or_else(|f| Err(trouble(conn, f)));
    conn.close(
        match done {
            Ok(_) => code::DONE,
            Err(Trouble::Refused) => code::NO,
            Err(Trouble::Groups) => code::GROUPS,
            Err(Trouble::Removed) => code::REMOVED,
            Err(_) => code::BAD,
        }
        .into(),
        b"",
    );
    done
}

/// The way to the computer that shows a code; `alpn` is what is said there ([`PAIR`], or
/// the pairing of something else that uses the same codes).
pub async fn find(ep: &Endpoint, alpn: &[u8], keys: &Keys, there: &Id, link: &Link, way: &Way, lan: Option<&Lan>) -> Option<Connection> {
    let end = Instant::now() + Duration::from_secs(30);
    let mut at: BTreeSet<SocketAddr> = link.addrs.iter().copied().collect();
    while Instant::now() < end {
        if let Some(l) = lan {
            l.call(&keys.beacon, Call::new(*there, port_of(ep), true)).await;
            let listen = async {
                loop {
                    let (b, from) = l.heard().await;
                    if let Some((_, a)) = lan::read(&keys.beacon, &b, from).filter(|(c, _)| c.id == *there && !c.ask) {
                        return a;
                    }
                }
            };
            if let Ok(a) = timeout(Duration::from_millis(700), listen).await {
                at.insert(a);
            }
        }
        let known: Vec<SocketAddr> = at.iter().copied().collect();
        match route_to_server(ep, way, there, &known, &link.public, "").await {
            Some(to) => {
                if let Ok(Ok(c)) = timeout(Duration::from_secs(8), ep.connect(to, alpn)).await {
                    return Some(c);
                }
                sleep(Duration::from_millis(500)).await;
            }
            None => sleep(Duration::from_millis(300)).await,
        }
    }
    None
}

/// Asks the person, and hears what the other one said: its `word` when both said yes.
pub async fn both_say_yes(tx: &mut SendStream, rx: &mut RecvStream, person: &mut Person, question: Question, word: impl FnOnce() -> Vec<u8>) -> Result<Result<Vec<u8>, Trouble>, Fault> {
    let _ = person.ask.send(question);
    let mine = async {
        let yes = person.answer.wait_for(Option::is_some).await.is_ok_and(|a| *a == Some(true));
        if !yes {
            return Ok(false);
        }
        send(tx, &word()).await.map(|()| true)
    };
    let both = async {
        tokio::pin!(mine);
        let theirs = recv(rx, 256);
        tokio::pin!(theirs);
        // A no needs no answer; a yes does.
        tokio::select! {
            m = &mut mine => match m? {
                true => theirs.await.map(Some),
                false => Ok(None),
            },
            t = &mut theirs => {
                let t = t?;
                Ok(mine.await?.then_some(t))
            }
        }
    };
    match timeout(Duration::from_secs(pair::ANSWER_LIVES), both).await {
        Err(_) => Ok(Err(Trouble::Expired)),
        Ok(both) => Ok(both?.ok_or(Trouble::Refused)),
    }
}

/// Both persons say yes to the same number; then the host lets the other in.
#[allow(clippy::too_many_arguments)]
async fn agree(conn: &Connection, tx: &mut SendStream, rx: &mut RecvStream, store: &Rc<RefCell<Store>>, meeting: Meeting, side: Host, number: String, person: &mut Person) -> Result<Result<String, Trouble>, Fault> {
    let other: Card = meeting.other.clone();
    let hosting = meeting.host() == Some(side);
    let question = Question { name: other.name.clone(), number, server: meeting.server };
    // Joining a group is signed by who joins, once it was said yes to.
    let word = || if hosting { Vec::new() } else { store.borrow().consent(&other.group) };
    let consent = match both_say_yes(tx, rx, person, question, word).await? {
        Ok(c) => c,
        Err(why) => return Ok(Err(why)),
    };
    if hosting {
        let words = if meeting.server { store.borrow_mut().admit_server(&other, consent, now()) } else { store.borrow_mut().admit(&other, consent) };
        let words = match words {
            Ok(w) => w,
            // Removed while the persons looked at the number.
            Err(Refused::Stranger) => return Ok(Err(Trouble::Removed)),
            Err(e) => return Err(Fault::Refused(e)),
        };
        send(tx, &words).await?;
        recv(rx, 1).await?;
    } else {
        let words = recv(rx, HELLO_MAX).await?;
        let joined = store.borrow_mut().join(&other, &words);
        match joined {
            Ok(()) => {}
            Err(Refused::Stranger) => return Ok(Err(Trouble::Removed)),
            Err(e) => return Err(Fault::Refused(e)),
        }
        send(tx, &[1]).await?;
        let _ = timeout(Duration::from_secs(3), conn.closed()).await;
    }
    Ok(Ok(other.name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(s: &str) -> SocketAddr {
        s.parse().unwrap()
    }

    #[test]
    fn local_only_means_the_networks_one_is_on() {
        let mine = [a("192.168.1.7:1"), a("100.70.1.2:1"), a("[2001:db8:1:2::7]:1")];
        for yes in ["192.168.1.200:9", "100.100.3.4:9", "[2001:db8:1:2::9]:9"] {
            assert!(near(&a(yes), &mine), "{yes}");
        }
        for no in ["192.168.2.7:9", "8.8.8.8:9", "[2001:db8:1:3::9]:9", "10.0.0.1:9"] {
            assert!(!near(&a(no), &mine), "{no}");
        }
        // The same /24 on the internet is no local network.
        assert!(!near(&a("93.184.216.9:1"), &[a("93.184.216.34:1")]));
    }

    #[test]
    fn no_relay_unless_chosen() {
        assert!(!Way::default().relayed());
        assert!(!Way { relay: "https://relay.example".into(), ..Way::default() }.relayed());
        assert!(!Way { net: Net::Own, relay: "no address".into(), ..Way::default() }.relayed());
        let own = Way { net: Net::Own, relay: "https://relay.example".into(), ..Way::default() };
        assert_eq!(own.relays().iter().map(|r| r.to_string()).collect::<Vec<_>>(), ["https://relay.example/"]);
        assert_eq!(Way { net: Net::Public, ..Way::default() }.relays().len(), 4);
    }
}
