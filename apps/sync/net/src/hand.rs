//! Sign-ins handed from one computer of the group to another, once: the two are connected
//! to each other, without a relay between them, and both persons said yes. What is said
//! goes from memory to memory and is encrypted for the one connection; no part of it is
//! ever a document, and a server does not know this protocol.
//!
//! 1. the sender says for which sites, and how many cookies ([`Offer`]);
//! 2. the receiver asks its person, waits until its browser is closed, and only then says
//!    yes, so nothing has to be kept meanwhile;
//! 3. the sender sends them, the receiver puts them into its browser and says so.

use std::collections::BTreeSet;
use std::time::Duration;

use iroh::endpoint::Connection;
use iroh::{Endpoint, EndpointAddr};
use lite_sync_core::crypto::{decode, encode};
use lite_sync_core::jar::{site_of, Jar, JAR_MAX, SITES_MAX};
use serde::{Deserialize, Serialize};
use tokio::time::{sleep, timeout};
use zeroize::Zeroizing;

use crate::net::{recv, send};
use crate::now;

pub const HAND: &[u8] = b"lite/hand/1";
/// How long the other person has to say yes and close the browser.
pub const ANSWER: Duration = Duration::from_secs(600);
const OFFER_MAX: usize = 256 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offer {
    pub sites: Vec<String>,
    pub count: u32,
}

/// Why nothing was handed over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Not {
    /// No way there.
    Away,
    /// Only a relay connects the two.
    Relayed,
    /// The other person said no, or nothing.
    Refused,
    Failed,
}

/// Whether the two talk without anybody between them, given a moment to find the way.
async fn direct(conn: &Connection) -> bool {
    for _ in 0..40 {
        if conn.paths().iter().any(|p| p.is_selected() && !p.is_relay()) {
            return true;
        }
        sleep(Duration::from_millis(250)).await;
    }
    false
}

/// Offers `offer`, and sends what `fill` finds when the other one takes it. Returns how
/// many arrived.
pub async fn give(ep: &Endpoint, to: EndpointAddr, offer: Offer, fill: impl AsyncFnOnce() -> Option<Jar>) -> Result<u32, Not> {
    let conn = timeout(Duration::from_secs(15), ep.connect(to, HAND)).await.ok().and_then(Result::ok).ok_or(Not::Away)?;
    let work = async {
        if !direct(&conn).await {
            return Err(Not::Relayed);
        }
        let (mut tx, mut rx) = conn.open_bi().await.map_err(|_| Not::Away)?;
        send(&mut tx, &encode(&offer)).await.map_err(|_| Not::Away)?;
        let yes = timeout(ANSWER, recv(&mut rx, 1)).await.map_err(|_| Not::Refused)?.map_err(|_| Not::Refused)?;
        if yes != [1] {
            return Err(Not::Refused);
        }
        let jar = fill().await.ok_or(Not::Failed)?;
        let bytes = Zeroizing::new(encode(&jar));
        drop(jar);
        // (The way may have changed while the person thought about it.)
        if bytes.len() > JAR_MAX || !direct(&conn).await {
            return Err(Not::Failed);
        }
        send(&mut tx, &bytes).await.map_err(|_| Not::Failed)?;
        let n = timeout(Duration::from_secs(60), recv(&mut rx, 16)).await.map_err(|_| Not::Failed)?.map_err(|_| Not::Failed)?;
        decode::<Option<u32>>(&n).ok().flatten().ok_or(Not::Failed)
    };
    let done = work.await;
    conn.close(0u32.into(), b"");
    done
}

/// The receiver's side. `ask` is true when the person said yes and the browser is closed;
/// `put` puts them there.
pub async fn take(conn: &Connection, ask: impl AsyncFnOnce(Offer) -> bool, put: impl FnOnce(Jar, &BTreeSet<String>) -> Option<u32>) -> Result<u32, Not> {
    let work = async {
        if !direct(conn).await {
            return Err(Not::Relayed);
        }
        let first = Duration::from_secs(10);
        let (mut tx, mut rx) = timeout(first, conn.accept_bi()).await.map_err(|_| Not::Away)?.map_err(|_| Not::Away)?;
        let offer: Offer = decode(&timeout(first, recv(&mut rx, OFFER_MAX)).await.map_err(|_| Not::Away)?.map_err(|_| Not::Away)?).map_err(|_| Not::Failed)?;
        let sites: BTreeSet<String> = offer.sites.iter().cloned().collect();
        if sites.is_empty() || sites.len() > SITES_MAX || sites.iter().any(|s| site_of(s).as_ref() != Some(s)) {
            return Err(Not::Failed);
        }
        // Who gives up meanwhile closes the connection.
        let yes = tokio::select! {
            yes = timeout(ANSWER, ask(offer)) => yes.unwrap_or(false),
            _ = conn.closed() => return Err(Not::Away),
        };
        send(&mut tx, &[u8::from(yes)]).await.map_err(|_| Not::Away)?;
        if !yes {
            let _ = timeout(Duration::from_secs(5), conn.closed()).await;
            return Err(Not::Refused);
        }
        let bytes = Zeroizing::new(timeout(Duration::from_secs(60), recv(&mut rx, JAR_MAX)).await.map_err(|_| Not::Failed)?.map_err(|_| Not::Failed)?);
        let jar = decode::<Jar>(&bytes).ok().filter(|j| j.check(&sites, now()));
        let done = jar.and_then(|j| put(j, &sites));
        let _ = send(&mut tx, &encode(&done)).await;
        let _ = timeout(Duration::from_secs(5), conn.closed()).await;
        done.ok_or(Not::Failed)
    };
    let done = work.await;
    conn.close(0u32.into(), b"");
    done
}
