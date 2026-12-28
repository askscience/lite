use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{Read, Write};
use std::net::SocketAddr;
use std::os::fd::FromRawFd;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use iroh::endpoint::Connection;
use iroh::{Endpoint, SecretKey, TransportAddr};
use lite_sync_core::crypto::{decode, encode, random, Identity};
use lite_sync_core::id::{Id, Short};
use lite_sync_core::pair::{self, Card, Code, Link};
use lite_sync_core::status::Trouble;
use lite_sync_net::lan::{self, Call, Lan};
use lite_sync_net::net::{addrs, bind, both_say_yes, closed_with, exported, find, guest, id_of, port_of, recv, route, send, Fault, Gate, Guest, Person, Question, Way};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, watch};
use tokio::time::{sleep, timeout};

use crate::file::{Kept, Paired};
use crate::{Ask, Device, Failure, News, Source, SCHEME};

const PAIR: &[u8] = b"lite/phone-pair/1";
const LINK: &[u8] = b"lite/phone/1";
const CARD_MAX: usize = 4096;
const WORD_MAX: usize = 4096;
/// A connection where nothing moves for this long is given up.
const STILL: Duration = Duration::from_secs(20);
const PIECE: usize = 256 * 1024;

/// The first message of a connection between two paired devices.
#[derive(Serialize, Deserialize)]
enum Word {
    File { name: String, size: u64, tag: u64 },
    Talk,
}

type Tell = Arc<dyn Fn(News) + Send + Sync>;

pub struct Engine(mpsc::UnboundedSender<Ask>);

struct State {
    kept: Kept,
    file: PathBuf,
    inbox: PathBuf,
    name: String,
    way: Way,
    gate: Gate,
    tell: Tell,
    /// The open talks: how to say something in each. A newer one takes the place of the old.
    talks: BTreeMap<Id, Mouth>,
    /// The network changed: a talk that waits to try again tries now.
    moved: Rc<tokio::sync::Notify>,
}

type Mouth = mpsc::UnboundedSender<serde_json::Value>;

impl Engine {
    /// Starts it. `file` keeps the key and the pairs, what arrives goes into `inbox`,
    /// `name` is how this device is called on the other one. It ends when dropped.
    pub fn start(file: PathBuf, inbox: PathBuf, name: String, way: Way, tell: impl Fn(News) + Send + Sync + 'static) -> Engine {
        let (tx, rx) = mpsc::unbounded_channel();
        let tell: Tell = Arc::new(tell);
        let failed = tell.clone();
        let run = move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
            tokio::task::LocalSet::new().block_on(&rt, run(file, inbox, name, way, tell, rx))
        };
        std::thread::Builder::new()
            .name("phone-link".into())
            .spawn(move || {
                if let Err(why) = run() {
                    failed(News::Down { why });
                }
            })
            .expect("a thread");
        Engine(tx)
    }

    pub fn ask(&self, a: Ask) {
        let _ = self.0.send(a);
    }
}

impl State {
    fn devices(&self) {
        (self.tell)(News::Devices { name: self.name.clone(), devices: self.kept.paired.iter().map(|p| p.device.clone()).collect() });
    }

    fn changed(&self) {
        let ids: BTreeSet<Id> = self.kept.paired.iter().map(|p| p.device.id).collect();
        self.gate.set_to(ids, BTreeSet::new());
        if let Err(why) = self.kept.save(&self.file) {
            (self.tell)(News::Down { why: why.to_string() });
        }
        self.devices();
    }

    fn seen(&mut self, id: &Id, conn: &Connection) {
        let Some(at) = came_from(conn) else { return };
        if let Some(p) = self.kept.paired.iter_mut().find(|p| p.device.id == *id && p.device.at.first() != Some(&at)) {
            p.device.at.retain(|a| *a != at);
            p.device.at.insert(0, at);
            p.device.at.truncate(4);
            let _ = self.kept.save(&self.file);
        }
    }
}

fn came_from(conn: &Connection) -> Option<SocketAddr> {
    conn.paths().iter().filter(|p| p.is_selected()).find_map(|p| match p.remote_addr() {
        TransportAddr::Ip(a) => Some(*a),
        _ => None,
    })
}

async fn run(file: PathBuf, inbox: PathBuf, name: String, way: Way, tell: Tell, mut asks: mpsc::UnboundedReceiver<Ask>) -> Result<(), String> {
    let mut kept = Kept::load(&file).map_err(|e| e.to_string())?;
    let gate = Gate::default();
    let ep = bind(&kept.seed.0, kept.port, &[LINK], &way, Some(&gate)).await?;
    // The same port each time, so that the other one finds it where it was.
    kept.port = port_of(&ep);
    let lan = Lan::open(way.loopback).ok().filter(|_| !way.quiet).map(Rc::new);
    let st = Rc::new(RefCell::new(State { kept, file, inbox, name, way, gate, tell, talks: BTreeMap::new(), moved: Rc::default() }));
    st.borrow().changed();

    let mut talk: Option<tokio::task::JoinHandle<()>> = None;
    let mut pairing: Option<(tokio::task::JoinHandle<()>, watch::Sender<Option<bool>>)> = None;
    loop {
        let heard = async {
            match &lan {
                Some(l) => l.heard().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            a = asks.recv() => match a {
                None => break,
                Some(Ask::Show) => pairing = Some(pair_up(&st, None, pairing.take())),
                Some(Ask::Join { link }) => pairing = Some(pair_up(&st, Some(link), pairing.take())),
                Some(Ask::Answer { yes }) => {
                    if let Some((_, answer)) = &pairing {
                        let _ = answer.send(Some(yes));
                    }
                }
                Some(Ask::Cancel) => {
                    if let Some((task, _)) = pairing.take() {
                        task.abort();
                    }
                }
                Some(Ask::Talk { to }) => {
                    if let Some(t) = talk.take() {
                        t.abort();
                    }
                    let (ep, st, lan) = (ep.clone(), st.clone(), lan.clone());
                    talk = Some(tokio::task::spawn_local(async move { keep_talking(&ep, &st, lan.as_deref(), to).await }));
                }
                Some(Ask::Hush) => {
                    if let Some(t) = talk.take() {
                        t.abort();
                    }
                }
                Some(Ask::Say { to, what }) => {
                    if let Some(m) = st.borrow().talks.get(&to) {
                        let _ = m.send(what);
                    }
                }
                Some(Ask::Send { to, name, source, tag }) => {
                    let (ep, st, lan) = (ep.clone(), st.clone(), lan.clone());
                    tokio::task::spawn_local(async move {
                        let done = give(&ep, &st, lan.as_deref(), &to, &name, source, tag).await;
                        let tell = st.borrow().tell.clone();
                        tell(match done {
                            Ok(()) => News::Sent { name },
                            Err(why) => News::Unsent { name, why },
                        });
                    });
                }
                Some(Ask::Moved) => {
                    let (ep, moved) = (ep.clone(), st.borrow().moved.clone());
                    tokio::task::spawn_local(async move {
                        ep.network_change().await;
                        moved.notify_waiters();
                    });
                }
                Some(Ask::Forget { id }) => {
                    let mut s = st.borrow_mut();
                    s.kept.paired.retain(|p| p.device.id != id);
                    // (A talk ends with the last way to say something in it.)
                    s.talks.remove(&id);
                    s.changed();
                }
            },
            (b, from) = heard => {
                // "Where are you?": who asks has the secret of the pair.
                let who = st.borrow().kept.paired.iter().find_map(|p| lan::read(&p.call.0, &b, from).filter(|(c, _)| c.id == p.device.id && c.ask).map(|_| p.call));
                if let (Some(call), Some(l)) = (who, &lan) {
                    l.listen();
                    l.call(&call.0, Call::new(Id(*ep.id().as_bytes()), port_of(&ep), false)).await;
                }
            }
            incoming = ep.accept() => {
                let Some(incoming) = incoming else { break };
                let st = st.clone();
                tokio::task::spawn_local(async move {
                    if let Ok(Ok(conn)) = timeout(Duration::from_secs(10), async { incoming.await }).await {
                        take(&conn, &st).await;
                    }
                });
            }
        }
    }
    ep.close().await;
    Ok(())
}

// ---------- pairing ----------

type Pairing = (tokio::task::JoinHandle<()>, watch::Sender<Option<bool>>);

/// Shows a code, or goes to who shows one. Only one at a time.
fn pair_up(st: &Rc<RefCell<State>>, link: Option<String>, before: Option<Pairing>) -> Pairing {
    if let Some((task, _)) = before {
        task.abort();
    }
    let (answer_tx, answer) = watch::channel(None);
    let (ask, mut asked) = mpsc::unbounded_channel::<Question>();
    let person = Person { ask, answer, news: Box::new(|| {}) };
    let st = st.clone();
    let task = tokio::task::spawn_local(async move {
        let tell = st.borrow().tell.clone();
        let say = tell.clone();
        let questions = async move {
            while let Some(q) = asked.recv().await {
                say(News::Question { name: q.name, number: q.number });
            }
            std::future::pending::<()>().await
        };
        let work = async {
            match link {
                None => show(&st, person).await,
                Some(l) => join(&st, &l, person).await,
            }
        };
        let done = tokio::select! {
            d = work => d,
            () = questions => unreachable!(),
        };
        match done {
            Ok(p) => {
                let (id, name) = (p.device.id, p.device.name.clone());
                {
                    let mut s = st.borrow_mut();
                    s.kept.paired.retain(|o| o.device.id != id);
                    s.kept.paired.push(p);
                    s.changed();
                }
                tell(News::Paired { id, name });
            }
            Err(why) => tell(News::Unpaired { why }),
        }
    });
    (task, answer_tx)
}

/// `group` says nothing here: a phone has none.
fn card(st: &State, who: &Identity) -> Card {
    Card { id: who.id(), box_id: who.box_id(), name: st.name.clone(), group: Short([0; 16]), others: false }
}

fn lost(_: Fault) -> Trouble {
    Trouble::Lost
}

/// What only the two ends of this connection know, for their calls later on.
fn call_secret(conn: &Connection) -> Result<Id, Trouble> {
    let mut b = [0; 32];
    conn.export_keying_material(&mut b, b"lite-phone calls", b"").map_err(|_| Trouble::Lost)?;
    Ok(Id(b))
}

async fn show(st: &Rc<RefCell<State>>, mut person: Person) -> Result<Paired, Trouble> {
    let (way, tell, who, mine, port) = {
        let s = st.borrow();
        let who = Identity::from_seed(&s.kept.seed.0);
        let mine = card(&s, &who);
        (s.way.clone(), s.tell.clone(), who, mine, s.kept.port)
    };
    let code = Code::new();
    let keys = Rc::new(code.keys());
    let ep = bind(&keys.endpoint, 0, &[PAIR], &way, None).await.map_err(|_| Trouble::Lost)?;
    let lan = Lan::open(way.loopback).ok().filter(|_| !way.quiet);
    let link = Link { code: code.clone(), addrs: addrs(&ep, &way), public: Vec::new() }.text();
    let link = format!("{SCHEME}{}", link.split_once(':').map_or("", |l| l.1));
    tell(News::Code { code: code.shown(), link, seconds: pair::CODE_LIVES });

    let Guest { conn, mut tx, mut rx, knock, bind: tied } = guest(&ep, &keys, lan.as_ref(), Duration::from_secs(pair::CODE_LIVES)).await?;
    let run = async {
        let drawn = Id(random());
        let (w, meeting) = pair::welcome(&keys, &who, mine, knock, tied, &drawn, false);
        send(&mut tx, &encode(&w)).await.map_err(lost)?;
        let theirs: Id = decode(&recv(&mut rx, 64).await.map_err(lost)?).map_err(|_| Trouble::Lost)?;
        send(&mut tx, &encode(&drawn)).await.map_err(lost)?;
        let number = pair::number(&meeting, &theirs, &drawn);
        agree(&conn, &mut tx, &mut rx, meeting.other, number, port, true, &mut person).await
    };
    // Whoever gives up or is gone does not leave the other one waiting.
    let done = timeout(Duration::from_secs(pair::ANSWER_LIVES + 10), run).await.unwrap_or(Err(Trouble::Expired));
    end(&conn, &done);
    ep.close().await;
    done
}

async fn join(st: &Rc<RefCell<State>>, text: &str, mut person: Person) -> Result<Paired, Trouble> {
    // A code typed by hand comes without a scheme.
    let text = text.trim();
    let text = match text.strip_prefix(SCHEME) {
        Some(rest) => format!("lite-sync:{rest}"),
        None if text.contains(':') => return Err(Trouble::Code),
        None => text.into(),
    };
    let link = Link::read(&text).filter(|l| l.public.is_empty()).ok_or(Trouble::Code)?;
    let (way, who, mine, port) = {
        let s = st.borrow();
        let who = Identity::from_seed(&s.kept.seed.0);
        let mine = card(&s, &who);
        (s.way.clone(), who, mine, s.kept.port)
    };
    let keys = link.code.keys();
    let there = Id(*SecretKey::from_bytes(&keys.endpoint).public().as_bytes());
    // An endpoint of its own: who shows the code sees this device's name and key only
    // after it proved to be the right one.
    let ep = bind(&random(), 0, &[], &way, None).await.map_err(|_| Trouble::Lost)?;
    let lan = Lan::open(way.loopback).ok().filter(|_| !way.quiet);
    let conn = find(&ep, PAIR, &keys, &there, &link, &way, lan.as_ref()).await.ok_or(Trouble::Unfound)?;
    let run = async {
        let tied = exported(&conn).map_err(lost)?;
        let (mut tx, mut rx) = conn.open_bi().await.map_err(|_| Trouble::Lost)?;
        let knock = pair::knock(&keys, &who, mine, &tied);
        send(&mut tx, &encode(&knock)).await.map_err(lost)?;
        let w = decode(&recv(&mut rx, CARD_MAX).await.map_err(lost)?).map_err(|_| Trouble::Lost)?;
        let meeting = pair::check_welcome(&keys, knock, w, tied, false).map_err(|_| Trouble::Lost)?;
        let drawn = Id(random());
        send(&mut tx, &encode(&drawn)).await.map_err(lost)?;
        let theirs: Id = decode(&recv(&mut rx, 64).await.map_err(lost)?).map_err(|_| Trouble::Lost)?;
        pair::check_drawn(&meeting, &theirs).map_err(|_| Trouble::Lost)?;
        let number = pair::number(&meeting, &drawn, &theirs);
        agree(&conn, &mut tx, &mut rx, meeting.other, number, port, false, &mut person).await
    };
    let done = timeout(Duration::from_secs(pair::ANSWER_LIVES + 10), run).await.unwrap_or(Err(Trouble::Expired));
    end(&conn, &done);
    ep.close().await;
    done
}

const SAID_NO: u32 = 4;

/// Both persons say yes to the same number. `port` is where this device listens, `shows`
/// whether it is the one that shows the code.
#[allow(clippy::too_many_arguments)]
async fn agree(conn: &Connection, tx: &mut iroh::endpoint::SendStream, rx: &mut iroh::endpoint::RecvStream, other: Card, number: String, port: u16, shows: bool, person: &mut Person) -> Result<Paired, Trouble> {
    let question = Question { name: other.name.clone(), number, server: false };
    let said = tokio::select! {
        said = both_say_yes(tx, rx, person, question, || vec![1]) => said,
        _ = conn.closed() => Err(Fault::Lost),
    };
    match said {
        Ok(Ok(_)) => {}
        Ok(Err(why)) => return Err(why),
        Err(_) if closed_with(conn) == Some(SAID_NO) => return Err(Trouble::Refused),
        Err(_) => return Err(Trouble::Lost),
    }
    let call = call_secret(conn)?;
    // Where each listens from now on: on a network that passes no calls that is the only
    // way to find it again. The one that was given the code speaks first, hears the other
    // and closes. Closing overtakes what is still on its way, so nobody does it before
    // the other one has all it needs; and the side that shows the code keeps the pair
    // only when it was closed well, or it would know a device that does not know it.
    let last = Duration::from_secs(10);
    let at = came_from(conn);
    if !shows {
        send(tx, &port.to_be_bytes()).await.map_err(lost)?;
    }
    let theirs = timeout(last, recv(rx, 2)).await.map_err(|_| Trouble::Lost)?.map_err(lost)?;
    if shows {
        send(tx, &port.to_be_bytes()).await.map_err(lost)?;
        let _ = timeout(last, conn.closed()).await;
        if closed_with(conn) != Some(0) {
            return Err(Trouble::Lost);
        }
    }
    let port = u16::from_be_bytes(theirs.try_into().map_err(|_| Trouble::Lost)?);
    let at = at.filter(|_| port != 0).map(|a| SocketAddr::new(a.ip(), port));
    Ok(Paired { device: Device { id: other.id, name: other.name, at: at.into_iter().collect() }, call })
}

fn end(conn: &Connection, done: &Result<Paired, Trouble>) {
    let why = match done {
        Ok(_) => 0,
        Err(Trouble::Refused) => SAID_NO,
        Err(_) => 3,
    };
    conn.close(why.into(), b"");
}

// ---------- files ----------

/// The name a file gets here: no folders, no hidden files, nothing a file system or a
/// terminal trips over, at most 200 bytes with its ending kept.
pub fn clean_file(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or("");
    let hidden = |c: char| c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}');
    let s: String = last.chars().map(|c| if "<>:\"|?*".contains(c) { '_' } else { c }).filter(|c| !hidden(*c)).collect();
    let s = s.trim().trim_start_matches('.').trim();
    if s.is_empty() {
        return "file".into();
    }
    if s.len() <= 200 {
        return s.into();
    }
    let (stem, ext) = s.rsplit_once('.').filter(|(_, e)| e.len() <= 16).map_or((s, String::new()), |(b, e)| (b, format!(".{e}")));
    let mut cut = (200 - ext.len()).min(stem.len());
    while !stem.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}{ext}", &stem[..cut])
}

/// `a.jpg`, `a (2).jpg`…: never over a file that is there.
fn free(dir: &Path, name: &str) -> PathBuf {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    std::iter::once(name.to_string()).chain((2..).map(|n| format!("{stem} ({n}){ext}"))).map(|n| dir.join(n)).find(|p| p.symlink_metadata().is_err()).expect("some number is free")
}

fn open(source: Source) -> std::io::Result<File> {
    match source {
        Source::Path(p) => File::open(p),
        Source::Fd(fd) if fd >= 0 => {
            // SAFETY: the caller detached the descriptor and handed it over ([`Source::Fd`]).
            Ok(unsafe { File::from_raw_fd(fd) })
        }
        Source::Fd(_) => Err(std::io::ErrorKind::InvalidInput.into()),
    }
}

/// How often progress is told.
struct Pace(Instant);

impl Pace {
    fn due(&mut self) -> bool {
        let due = self.0.elapsed() >= Duration::from_millis(100);
        if due {
            self.0 = Instant::now();
        }
        due
    }
}

/// A connection to a paired device: where it was last, or where it answers from now.
async fn reach(ep: &Endpoint, st: &Rc<RefCell<State>>, lan: Option<&Lan>, to: &Id) -> Result<Connection, Failure> {
    let (way, known, call) = {
        let s = st.borrow();
        let p = s.kept.paired.iter().find(|p| p.device.id == *to).ok_or(Failure::Forgotten)?;
        (s.way.clone(), p.device.at.clone(), p.call)
    };
    let me = Id(*ep.id().as_bytes());
    // The answers come to a socket of its own: the engine's hears other calls meanwhile.
    let ears = lan.and_then(|_| Lan::open(way.loopback).ok());
    let mut at = known;
    for _ in 0..4 {
        if let Some(l) = &ears {
            l.call(&call.0, Call::new(me, port_of(ep), true)).await;
            let answer = async {
                loop {
                    let (b, from) = l.heard().await;
                    if let Some((_, a)) = lan::read(&call.0, &b, from).filter(|(c, _)| c.id == *to && !c.ask) {
                        return a;
                    }
                }
            };
            if let Ok(a) = timeout(Duration::from_millis(700), answer).await {
                at.retain(|k| *k != a);
                at.insert(0, a);
            }
        }
        if let Some(route) = route(ep, &way, to, &at, "") {
            if let Ok(Ok(c)) = timeout(Duration::from_secs(5), ep.connect(route, LINK)).await {
                return Ok(c);
            }
        } else {
            sleep(Duration::from_millis(300)).await;
        }
    }
    Err(Failure::Away)
}

async fn give(ep: &Endpoint, st: &Rc<RefCell<State>>, lan: Option<&Lan>, to: &Id, name: &str, source: Source, tag: u64) -> Result<(), Failure> {
    let mut f = open(source).map_err(|_| Failure::Unread)?;
    let meta = f.metadata().map_err(|_| Failure::Unread)?;
    if !meta.is_file() {
        return Err(Failure::Unread);
    }
    let size = meta.len();
    let conn = reach(ep, st, lan, to).await?;
    let tell = st.borrow().tell.clone();
    let run = async {
        let (mut tx, mut rx) = conn.open_bi().await.map_err(|_| Failure::Lost)?;
        send(&mut tx, &encode(&Word::File { name: name.into(), size, tag })).await.map_err(|_| Failure::Lost)?;
        let (mut done, mut pace) = (0u64, Pace(Instant::now()));
        let mut piece = vec![0; PIECE];
        while done < size {
            let want = piece.len().min(usize::try_from(size - done).unwrap_or(usize::MAX));
            // A file that shrinks meanwhile is not the file that was promised.
            let n = f.read(&mut piece[..want]).ok().filter(|n| *n > 0).ok_or(Failure::Unread)?;
            tokio::select! {
                sent = timeout(STILL, tx.write_all(&piece[..n])) => sent.map_err(|_| Failure::Lost)?.map_err(|_| Failure::Lost)?,
                // It says no in the middle when it has no room.
                _ = rx.received_reset() => return Err(Failure::Lost),
            }
            done += n as u64;
            if pace.due() {
                tell(News::Progress { out: true, name: name.into(), done, size });
            }
        }
        let _ = tx.finish();
        match timeout(STILL, recv(&mut rx, 1)).await {
            Ok(Ok(b)) if b == [1] => Ok(()),
            Ok(Ok(_)) => Err(Failure::Unkept),
            _ => Err(Failure::Lost),
        }
    };
    let done = run.await;
    let done = match (done, closed_with(&conn)) {
        (Err(Failure::Lost), Some(1 | 2)) => Err(Failure::Forgotten),
        (Err(Failure::Lost), Some(NO_ROOM)) => Err(Failure::Unkept),
        (d, _) => d,
    };
    if done.is_ok() {
        st.borrow_mut().seen(to, &conn);
    }
    conn.close(0u32.into(), b"");
    done
}

const NO_ROOM: u32 = 9;

/// The gate let `conn` in: it is a paired device.
async fn take(conn: &Connection, st: &Rc<RefCell<State>>) {
    let from = id_of(conn);
    let (tell, inbox) = {
        let mut s = st.borrow_mut();
        s.seen(&from, conn);
        (s.tell.clone(), s.inbox.clone())
    };
    let run = async {
        let (mut tx, mut rx) = timeout(STILL, conn.accept_bi()).await.ok()?.ok()?;
        let (name, size, tag) = match decode(&timeout(STILL, recv(&mut rx, WORD_MAX)).await.ok()?.ok()?).ok()? {
            Word::File { name, size, tag } => (name, size, tag),
            Word::Talk => {
                send(&mut tx, &[1]).await.ok()?;
                converse(conn, tx, rx, st, from).await;
                return Some(());
            }
        };
        let name = clean_file(&name);
        let part = Part(inbox.join(format!(".{}.part", Short(random()))));
        let kept: Result<(), ()> = async {
            std::fs::create_dir_all(&inbox).map_err(|_| ())?;
            let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&part.0).map_err(|_| ())?;
            let (mut done, mut pace) = (0u64, Pace(Instant::now()));
            while done < size {
                let c = timeout(STILL, rx.read_chunk(PIECE)).await.map_err(|_| ())?.map_err(|_| ())?.ok_or(())?;
                done += c.len() as u64;
                if done > size {
                    return Err(());
                }
                f.write_all(&c).map_err(|_| conn.close(NO_ROOM.into(), b""))?;
                if pace.due() {
                    tell(News::Progress { out: false, name: name.clone(), done, size });
                }
            }
            f.sync_all().map_err(|_| ())
        }
        .await;
        let path = kept.ok().and_then(|()| {
            let path = free(&inbox, &name);
            // (link and not rename: it fails instead of replacing what came there meanwhile.)
            std::fs::hard_link(&part.0, &path).or_else(|_| if path.exists() { Err(std::io::ErrorKind::AlreadyExists.into()) } else { std::fs::rename(&part.0, &path) }).ok().map(|()| path)
        });
        let _ = send(&mut tx, &[u8::from(path.is_some())]).await;
        let _ = tx.finish();
        if let Some(path) = path {
            tell(News::Got { from, name, path, size, tag });
        }
        // The other one closes when it has read the answer.
        let _ = timeout(Duration::from_secs(5), conn.closed()).await;
        Some(())
    };
    run.await;
    conn.close(0u32.into(), b"");
}

// ---------- talks ----------

/// The longest message of a talk. (Pictures travel in them, made small.)
const SAY_MAX: usize = 8 * 1024 * 1024;

/// Opens a talk, and again when it breaks, waiting longer each time it fails.
async fn keep_talking(ep: &Endpoint, st: &Rc<RefCell<State>>, lan: Option<&Lan>, to: Id) {
    let (tell, moved) = (st.borrow().tell.clone(), st.borrow().moved.clone());
    let mut wait = 1;
    loop {
        let open = async {
            let conn = reach(ep, st, lan, &to).await?;
            let start = async {
                let (mut tx, mut rx) = conn.open_bi().await.ok()?;
                send(&mut tx, &encode(&Word::Talk)).await.ok()?;
                // It says yes first: who was forgotten is only told after connecting.
                timeout(STILL, recv(&mut rx, 1)).await.ok()?.ok()?;
                Some((tx, rx))
            };
            match (start.await, closed_with(&conn)) {
                (Some((tx, rx)), _) => Ok((conn, tx, rx)),
                (None, Some(1 | 2)) => Err(Failure::Forgotten),
                (None, _) => Err(Failure::Lost),
            }
        };
        match open.await {
            Ok((conn, tx, rx)) => {
                st.borrow_mut().seen(&to, &conn);
                let from = Instant::now();
                let end = converse(&conn, tx, rx, st, to).await;
                if from.elapsed() > Duration::from_secs(10) {
                    wait = 1;
                }
                if end == Failure::Forgotten {
                    return;
                }
            }
            Err(Failure::Forgotten) => return tell(News::Silent { with: to, why: Failure::Forgotten }),
            Err(why) => tell(News::Silent { with: to, why }),
        }
        tokio::select! {
            () = sleep(Duration::from_secs(wait)) => wait = (wait * 2).min(15),
            () = moved.notified() => wait = 1,
        }
    }
}

/// Both sides of an open talk, until one of them is gone: why it ended.
async fn converse(conn: &Connection, mut tx: iroh::endpoint::SendStream, mut rx: iroh::endpoint::RecvStream, st: &Rc<RefCell<State>>, with: Id) -> Failure {
    let (mouth, mut words) = mpsc::unbounded_channel::<serde_json::Value>();
    let tell = {
        let mut s = st.borrow_mut();
        s.talks.insert(with, mouth.clone());
        s.tell.clone()
    };
    tell(News::Talking { with });
    // (Two loops and not one: a message half read must not be dropped for one to say.)
    let hear = async {
        while let Ok(b) = recv(&mut rx, SAY_MAX).await {
            let Ok(what) = serde_json::from_slice(&b) else { return };
            tell(News::Said { from: with, what });
        }
    };
    let mine = mouth.downgrade();
    let say = async {
        drop(mouth);
        while let Some(w) = words.recv().await {
            let b = serde_json::to_vec(&w).unwrap_or_default();
            if b.len() <= SAY_MAX && !matches!(timeout(STILL, send(&mut tx, &b)).await, Ok(Ok(()))) {
                return;
            }
        }
    };
    tokio::select! {
        () = hear => {}
        () = say => {}
        _ = conn.closed() => {}
    }
    // (Before closing here too: that would take the place of the other one's reason.)
    let why = if matches!(closed_with(conn), Some(1 | 2)) { Failure::Forgotten } else { Failure::Lost };
    conn.close(0u32.into(), b"");
    let mut s = st.borrow_mut();
    // A newer talk with the same device is not this one's to end.
    let ours = match (s.talks.get(&with), mine.upgrade()) {
        (Some(now), Some(m)) => now.same_channel(&m),
        (Some(_), None) => false,
        (None, _) => true,
    };
    if ours {
        s.talks.remove(&with);
        drop(s);
        tell(News::Silent { with, why });
    }
    why
}

/// A file half way, gone when nobody finishes it.
struct Part(PathBuf);

impl Drop for Part {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_stay_in_the_folder() {
        for (from, to) in [("a.jpg", "a.jpg"), ("../../etc/passwd", "passwd"), ("..", "file"), ("", "file"), (".bashrc", "bashrc"), ("a\\b.txt", "b.txt"), ("x\n\u{202e}y.txt", "xy.txt"), ("a:b?.txt", "a_b_.txt")] {
            assert_eq!(clean_file(from), to, "{from:?}");
        }
        let long = clean_file(&format!("{}.jpeg", "è".repeat(300)));
        assert!(long.len() <= 200 && long.ends_with(".jpeg"));
    }

    #[test]
    fn nothing_is_replaced() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(free(d.path(), "a.b.txt"), d.path().join("a.b.txt"));
        std::fs::write(d.path().join("a.b.txt"), b"").unwrap();
        std::fs::write(d.path().join("a.b (2).txt"), b"").unwrap();
        assert_eq!(free(d.path(), "a.b.txt"), d.path().join("a.b (3).txt"));
    }
}
