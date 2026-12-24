//! Between a computer and a server: a visit, from both sides; how a server is paired; and
//! how a recovery code gets a group back. The messages are in lite-sync-core's `shelf`.
//!
//! The server never calls anybody. What it says of the group counts only as far as the
//! group's computers signed it: it can close a connection, not end a membership.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::rc::Rc;
use std::time::Duration;

use iroh::endpoint::{Connection, SendStream};
use iroh::{Endpoint, EndpointAddr};
use lite_sync_core::crypto::{decode, encode, random, Refused};
use lite_sync_core::depot::{About, Depot};
use lite_sync_core::id::Id;
use lite_sync_core::paper::Paper;
use lite_sync_core::pair::{self, Keys, Say};
use lite_sync_core::shelf::{self, call_secret, Ask, Done, List, Put, Want};
use lite_sync_core::status::Trouble;
use lite_sync_core::store::{Store, Taken, BLOBS_MAX, HELLO_MAX, SEALED_MAX, TOTAL_MAX};
use tokio::time::{timeout, Instant};

use crate::lan::{self, Call, Lan};
use crate::net::{both_say_yes, code, closed_with, finish, guest, id_of, port_of, recv, route, route_to_server, send, Fault, Guest, Person, Question, Way, KNOCK_MAX};
use crate::now;

pub const STORE: &[u8] = b"lite/store/1";

/// The longest a visit takes: a first one over a slow line carries a few megabytes.
const VISIT: Duration = Duration::from_secs(300);

async fn send_all<'a>(tx: &mut SendStream, blobs: impl Iterator<Item = &'a [u8]>) -> Result<(), Fault> {
    for b in blobs {
        send(tx, b).await?;
    }
    send(tx, &[]).await
}

async fn connect(ep: &Endpoint, to: EndpointAddr) -> Result<Connection, Fault> {
    timeout(Duration::from_secs(15), ep.connect(to, STORE)).await.map_err(|_| Fault::Lost)?.map_err(|_| Fault::Lost)
}

fn end(conn: &Connection, f: Option<Fault>) {
    let why = match f {
        None => code::DONE,
        // It was told, by the group's own words.
        Some(Fault::Removed) => code::TOLD,
        Some(Fault::Refused(_)) => code::BAD,
        Some(_) => code::DONE,
    };
    conn.close(why.into(), b"");
}

/// A computer's visit: takes what is new there, gives what is missing. Whether it went
/// through a relay is told too.
pub async fn visit(ep: &Endpoint, to: EndpointAddr, store: &Rc<RefCell<Store>>, shared: &BTreeSet<String>) -> Result<(Taken, bool), Fault> {
    let conn = connect(ep, to).await?;
    let done = timeout(VISIT, call(&conn, store, shared)).await.unwrap_or(Err(Fault::Lost));
    let relayed = conn.paths().iter().any(|p| p.is_selected() && p.is_relay());
    end(&conn, done.err());
    done.map(|t| (t, relayed))
}

/// The refusals of [`Store::take_greeting`].
fn greeted(r: Refused) -> Fault {
    match r {
        Refused::Group => Fault::Removed,
        Refused::Stranger => Fault::Gone,
        r => Fault::Refused(r),
    }
}

async fn fetch(tx: &mut SendStream, rx: &mut iroh::endpoint::RecvStream, want: &Want) -> Result<Vec<Vec<u8>>, Fault> {
    send(tx, &encode(want)).await?;
    let (mut got, mut total) = (Vec::new(), 0);
    loop {
        let b = recv(rx, SEALED_MAX).await?;
        if b.is_empty() {
            return Ok(got);
        }
        total += b.len();
        if got.len() == want.items.len() || total > TOTAL_MAX {
            return Err(Fault::Refused(Refused::Malformed));
        }
        got.push(b);
    }
}

async fn call(conn: &Connection, store: &Rc<RefCell<Store>>, shared: &BTreeSet<String>) -> Result<Taken, Fault> {
    let server = id_of(conn);
    let (mut tx, mut rx) = conn.open_bi().await.map_err(|_| Fault::Lost)?;
    let hello = store.borrow().hello();
    let ((), theirs) = tokio::try_join!(send(&mut tx, &hello), recv(&mut rx, HELLO_MAX))?;
    store.borrow_mut().take_greeting(&server, &theirs, now()).map_err(greeted)?;

    send(&mut tx, &encode(&Ask { at: None })).await?;
    let list: List = decode(&recv(&mut rx, shelf::LIST_MAX).await?).map_err(Fault::Refused)?;
    let mut taken = Taken::default();
    let mut asked = BTreeSet::new();
    loop {
        let mut want = store.borrow_mut().shelf_list(&server, &list, shared, now());
        want.items.retain(|i| asked.insert(*i));
        if want.items.is_empty() {
            break;
        }
        let blobs = fetch(&mut tx, &mut rx, &want).await?;
        let t = store.borrow_mut().shelf_take(&server, &want, &blobs, shared, now()).map_err(Fault::Refused)?;
        taken = Taken { changed: taken.changed || t.changed, touched: taken.touched.and(t.touched), more: false };
    }
    send(&mut tx, &encode(&Want::default())).await?;

    let (put, blobs) = store.borrow_mut().shelf_put(&server, &list, shared);
    let more = store.borrow().more();
    send(&mut tx, &encode(&put)).await?;
    send_all(&mut tx, blobs.iter().map(|b| b.bytes.as_slice())).await?;
    let done: Done = decode(&recv(&mut rx, 64).await?).map_err(Fault::Refused)?;
    store.borrow_mut().shelf_done(&server, &blobs, done);
    taken.more = more && done.stored > 0 && !done.full;
    Ok(taken)
}

/// Everything the server had at `at`, of whatever the group shares.
pub async fn as_it_was(ep: &Endpoint, to: EndpointAddr, store: &Rc<RefCell<Store>>, at: u64) -> Result<Vec<Vec<u8>>, Fault> {
    let conn = connect(ep, to).await?;
    let work = async {
        let (mut tx, mut rx) = conn.open_bi().await.map_err(|_| Fault::Lost)?;
        let hello = store.borrow().hello();
        let ((), theirs) = tokio::try_join!(send(&mut tx, &hello), recv(&mut rx, HELLO_MAX))?;
        store.borrow_mut().take_greeting(&id_of(&conn), &theirs, now()).map_err(greeted)?;
        send(&mut tx, &encode(&Ask { at: Some(at) })).await?;
        let list: List = decode(&recv(&mut rx, shelf::LIST_MAX).await?).map_err(Fault::Refused)?;
        let (mut out, mut want, mut size) = (Vec::new(), Want::default(), 0);
        for i in &list.items {
            if want.items.len() == BLOBS_MAX || size + i.size as usize > TOTAL_MAX {
                out.extend(fetch(&mut tx, &mut rx, &want).await?);
                (want, size) = (Want::default(), 0);
            }
            want.items.push((i.author, i.slot, i.copy));
            size += i.size as usize;
        }
        if !want.items.is_empty() {
            out.extend(fetch(&mut tx, &mut rx, &want).await?);
        }
        Ok(out)
    };
    let done = timeout(VISIT, work).await.unwrap_or(Err(Fault::Lost));
    end(&conn, done.as_ref().err().copied());
    done
}

/// What a visit did to the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Served {
    Done,
    /// The caller is out, and was told so.
    Told,
    /// This server is out of the group and has nothing of it any more.
    Out,
}

/// The server's side of a visit, for one the gate let in.
pub async fn serve(conn: &Connection, depot: &Rc<RefCell<Depot>>, about: &About) -> Result<Served, Fault> {
    let done = timeout(VISIT, answer(conn, depot, about)).await.unwrap_or(Err(Fault::Lost));
    let why = match done {
        Ok(Served::Done) => {
            // The computer has the last word.
            let _ = timeout(Duration::from_secs(5), conn.closed()).await;
            code::DONE
        }
        // To a computer that removes it: it knows.
        Ok(Served::Out) => code::TOLD,
        Ok(Served::Told) => code::REMOVED,
        Err(Fault::Refused(Refused::Stranger)) => code::STRANGER,
        Err(Fault::Refused(_)) => code::BAD,
        Err(_) => code::DONE,
    };
    conn.close(why.into(), b"");
    done
}

async fn answer(conn: &Connection, depot: &Rc<RefCell<Depot>>, about: &About) -> Result<Served, Fault> {
    let peer = id_of(conn);
    let Some(greeting) = depot.borrow().greeting(&peer) else { return Err(Fault::Refused(Refused::Stranger)) };
    let (mut tx, mut rx) = timeout(Duration::from_secs(10), conn.accept_bi()).await.map_err(|_| Fault::Lost)?.map_err(|_| Fault::Lost)?;
    if !depot.borrow().callers().0.contains(&peer) {
        // It hears why, and nothing it says is heard.
        let _ = send(&mut tx, &greeting).await;
        let _ = timeout(Duration::from_secs(5), conn.closed()).await;
        if closed_with(conn).is_some_and(|c| c != code::BAD) {
            depot.borrow_mut().told(&peer);
        }
        return Ok(Served::Told);
    }
    let ((), theirs) = tokio::try_join!(send(&mut tx, &greeting), recv(&mut rx, HELLO_MAX))?;
    let out = |r: Refused| match r {
        Refused::Group => None,
        r => Some(Fault::Refused(r)),
    };
    let heard = depot.borrow_mut().take_greeting(&peer, &theirs);
    if let Err(e) = heard {
        return out(e).map_or(Ok(Served::Out), Err);
    }
    let ask: Ask = decode(&recv(&mut rx, 64).await?).map_err(Fault::Refused)?;
    let list = encode(&depot.borrow().list(&peer, ask.at, about));
    send(&mut tx, &list).await?;
    loop {
        let want: Want = decode(&recv(&mut rx, shelf::WANT_MAX).await?).map_err(Fault::Refused)?;
        if want.items.is_empty() {
            break;
        }
        if want.items.len() > BLOBS_MAX {
            return Err(Fault::Refused(Refused::Malformed));
        }
        for (author, slot, copy) in &want.items {
            // (Replaced meanwhile: the computer asks again another time.)
            let blob = depot.borrow().blob(author, slot, *copy);
            if let Some(b) = blob {
                send(&mut tx, &b).await?;
            }
        }
        send(&mut tx, &[]).await?;
    }
    let put: Put = decode(&recv(&mut rx, shelf::PUT_MAX).await?).map_err(Fault::Refused)?;
    let heard = depot.borrow_mut().take_put(&peer, &put);
    if let Err(e) = heard {
        return out(e).map_or(Ok(Served::Out), Err);
    }
    let (mut done, mut n) = (Done::default(), 0);
    loop {
        let b = recv(&mut rx, SEALED_MAX).await?;
        if b.is_empty() {
            break;
        }
        n += 1;
        if n > BLOBS_MAX {
            return Err(Fault::Refused(Refused::Malformed));
        }
        // One written at a time; the next is read when it is on the disk.
        if !done.full {
            match depot.borrow_mut().take_blob(&peer, &b, now()).map_err(Fault::Refused)? {
                true => done.stored += 1,
                false => done.full = true,
            }
        }
    }
    send(&mut tx, &encode(&done)).await?;
    Ok(Served::Done)
}

/// The server shows a code (`ep` has the key that comes out of it) and is taken on by the
/// computer that knows it. Returns that one's name.
pub async fn take_on(ep: &Endpoint, keys: Rc<Keys>, depot: &Rc<RefCell<Depot>>, name: &str, mut person: Person, lan: Option<&Lan>, lives: Duration) -> Result<String, Trouble> {
    let Guest { conn, mut tx, mut rx, mut knock, bind } = guest(ep, &keys, lan, lives).await?;
    let run = async {
        let (mut told, mut heard) = (false, false);
        let (meeting, mine, theirs) = loop {
            // One that was removed while it was away starts anew first.
            let known = depot.borrow().group().is_some_and(|g| g.id == knock.card().group && !g.has(&knock.card().id));
            if known && !told {
                told = true;
                let news = depot.borrow().greeting(&knock.card().id).ok_or(Fault::Refused(Refused::Stranger))?;
                let news: shelf::Greeting = decode(&news).map_err(Fault::Refused)?;
                send(&mut tx, &encode(&Say::<pair::Welcome>::News(news.ops))).await?;
                knock = decode(&recv(&mut rx, KNOCK_MAX).await?).map_err(Fault::Refused)?;
                pair::check_knock(&keys, &knock, &bind).map_err(Fault::Refused)?;
            }
            let mine = Id(random());
            let (w, meeting) = {
                let d = depot.borrow();
                pair::welcome(&keys, d.who(), d.card(name), knock.clone(), bind, &mine, true)
            };
            send(&mut tx, &encode(&Say::Serve(w))).await?;
            match decode::<Say<Id>>(&recv(&mut rx, HELLO_MAX).await?).map_err(Fault::Refused)? {
                Say::It(theirs) => break (meeting, mine, theirs),
                // This server was removed while it was off.
                Say::News(n) if !heard => {
                    heard = true;
                    let _ = depot.borrow_mut().learn(&n);
                    depot.borrow_mut().prepare().map_err(|_| Fault::Lost)?;
                    (person.news)();
                }
                Say::News(_) | Say::Serve(_) => return Err(Fault::Refused(Refused::Malformed)),
            }
        };
        if meeting.host().is_none() {
            conn.close(code::GROUPS.into(), b"");
            return Ok(Err(Trouble::Groups));
        }
        send(&mut tx, &encode(&mine)).await?;
        let other = meeting.other.clone();
        let question = Question { name: other.name.clone(), number: pair::number(&meeting, &theirs, &mine), server: false };
        let word = || depot.borrow().consent(&other.group);
        if let Err(why) = both_say_yes(&mut tx, &mut rx, &mut person, question, word).await? {
            return Ok(Err(why));
        }
        let words = recv(&mut rx, HELLO_MAX).await?;
        let taken = depot.borrow_mut().serve(&other, &words);
        match taken {
            Ok(()) => {}
            Err(Refused::Stranger) => return Ok(Err(Trouble::Removed)),
            Err(e) => return Err(Fault::Refused(e)),
        }
        send(&mut tx, &[1]).await?;
        let _ = timeout(Duration::from_secs(3), conn.closed()).await;
        Ok(Ok(other.name))
    };
    let done = run.await;
    finish(&conn, done)
}

/// Looks for the server of a recovery code on this network: it answers a call that only
/// somebody who knows the code can make.
pub async fn look_for(lan: &Lan, paper: &Id, port: u16) -> Vec<(Id, SocketAddr)> {
    let secret = call_secret(paper);
    let mut found = Vec::new();
    for _ in 0..4 {
        lan.call(&secret, Call::new(*paper, port, true)).await;
        let end = Instant::now() + Duration::from_millis(800);
        while let Ok((b, from)) = tokio::time::timeout_at(end, lan.heard()).await {
            if let Some((c, at)) = lan::read(&secret, &b, from).filter(|(c, _)| c.id != *paper && !c.ask) {
                if !found.contains(&(c.id, at)) {
                    found.push((c.id, at));
                }
            }
        }
        if !found.is_empty() {
            break;
        }
    }
    found
}

/// Gets a group back with its recovery code: calls the server as the code, reads who is
/// in the group and its key, and lets this computer in. `ep` has the code's identity.
pub async fn recover(ep: &Endpoint, way: &Way, paper: &Paper, servers: &[(Id, SocketAddr)], store: &Rc<RefCell<Store>>) -> Result<(), Trouble> {
    let who = paper.identity();
    let mut why = Trouble::Unfound;
    for (server, at) in servers {
        // Whoever typed the address wants to go there.
        let Some(to) = route_to_server(ep, way, server, &[], &[at.to_string()], "").await else { continue };
        let Ok(conn) = connect(ep, to).await else { continue };
        let work = async {
            let (mut tx, mut rx) = conn.open_bi().await.map_err(|_| Fault::Lost)?;
            let mine = encode(&shelf::Greeting { v: shelf::V, ops: Vec::new() });
            let ((), theirs) = tokio::try_join!(send(&mut tx, &mine), recv(&mut rx, HELLO_MAX))?;
            let theirs: shelf::Greeting = decode(&theirs).map_err(Fault::Refused)?;
            send(&mut tx, &encode(&Ask { at: None })).await?;
            let list: List = decode(&recv(&mut rx, shelf::LIST_MAX).await?).map_err(Fault::Refused)?;
            let group = store.borrow().recovered(&who, &theirs.ops, &list.envelopes).map_err(Fault::Refused)?;
            if !group.is_server(server) {
                return Err(Fault::Gone);
            }
            send(&mut tx, &encode(&Want::default())).await?;
            // The statement that lets this computer in, signed by the code.
            send(&mut tx, &encode(&Put { ops: group.ops().to_vec(), ..Put::default() })).await?;
            send(&mut tx, &[]).await?;
            let _: Done = decode(&recv(&mut rx, 64).await?).map_err(Fault::Refused)?;
            store.borrow_mut().adopt(group);
            // (Where only a word of its owner leads, it is one of its public addresses.)
            let near = route(ep, way, server, &[*at], "").is_some_and(|a| a.ip_addrs().next().is_some());
            let there = [at.to_string()];
            let public: &[String] = if near { &[] } else { &there };
            store.borrow_mut().place(*server, &there, public, now());
            Ok(())
        };
        let done = timeout(Duration::from_secs(30), work).await.unwrap_or(Err(Fault::Lost));
        end(&conn, done.err());
        match done {
            Ok(()) => return Ok(()),
            Err(Fault::Refused(Refused::Group)) => return Err(Trouble::Groups),
            Err(Fault::Refused(Refused::Stranger)) => why = Trouble::Removed,
            Err(_) if closed_with(&conn).is_some() => why = Trouble::Removed,
            Err(_) => {}
        }
    }
    Err(why)
}

/// A server hears a call: which address to answer, and with what. It answers computers
/// of its group that call it by its name, and a recovery code by the code's.
pub fn called(depot: &Depot, ep: &Endpoint, b: &[u8], from: SocketAddr) -> Option<([u8; 32], Call)> {
    let me = depot.id();
    let members = depot.callers().0;
    let read = |id: &Id| {
        let secret = call_secret(id);
        lan::read(&secret, b, from).filter(|(c, _)| c.ask && c.id != me && members.contains(&c.id)).map(|_| secret)
    };
    let secret = std::iter::once(&me).chain(&members).find_map(read)?;
    Some((secret, Call::new(me, port_of(ep), false)))
}
