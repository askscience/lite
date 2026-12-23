//! Finding each other on the local network, with nobody's help: a computer that starts,
//! or has news, calls once by multicast, and the ones that know it connect to it.
//! The same call goes out as a broadcast: many Wi-Fi routers do not pass multicast from
//! one computer to another. Hearing it twice does no harm.
//!
//! A call is sealed with a key of the group (or of the pairing code): others on the
//! network see that something of 75 random bytes was sent, not by whom or for what. It
//! proves nothing by itself, and need not: repeated or sent from elsewhere it only leads
//! to a connection, and that has to come from the right key.

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use lite_sync_core::crypto::{decode, derive, encode, open, seal};
use lite_sync_core::id::Id;
use serde::{Deserialize, Serialize};
use tokio::net::UdpSocket;

const GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 76, 84);
const PORT: u16 = 7684;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Call {
    pub id: Id,
    /// Where its endpoint listens, on the address the call came from.
    pub port: [u8; 2],
    /// Wants to hear who else is there (a computer that was given a code).
    pub ask: bool,
}

impl Call {
    pub fn new(id: Id, port: u16, ask: bool) -> Call {
        Call { id, port: port.to_be_bytes(), ask }
    }
}

fn key(secret: &[u8; 32]) -> [u8; 32] {
    *derive(secret, "calls on the local network")
}

pub struct Lan {
    sock: UdpSocket,
    loopback: bool,
}

/// This computer's IPv4 address on each network it is on, and the network's broadcast
/// address; no tunnels (their other end is no local network).
fn networks() -> Vec<(Ipv4Addr, Option<Ipv4Addr>)> {
    let mut out = Vec::new();
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills a list that is walked and freed here; each entry is
    // checked for null before it is read as the type its family says.
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return out;
        }
        let mut p = list;
        while !p.is_null() {
            let i = &*p;
            let f = i.ifa_flags as i32;
            let on = f & libc::IFF_UP != 0 && f & libc::IFF_MULTICAST != 0 && f & (libc::IFF_LOOPBACK | libc::IFF_POINTOPOINT) == 0;
            if on && !i.ifa_addr.is_null() && (*i.ifa_addr).sa_family as i32 == libc::AF_INET {
                let a = &*(i.ifa_addr as *const libc::sockaddr_in);
                let to = i.ifa_ifu as *const libc::sockaddr_in;
                let all = (f & libc::IFF_BROADCAST != 0 && !to.is_null() && (*to).sin_family as i32 == libc::AF_INET).then(|| Ipv4Addr::from(u32::from_be((*to).sin_addr.s_addr)));
                out.push((Ipv4Addr::from(u32::from_be(a.sin_addr.s_addr)), all.filter(|b| !b.is_unspecified())));
            }
            p = i.ifa_next;
        }
        libc::freeifaddrs(list);
    }
    out.truncate(16);
    out
}

impl Lan {
    pub fn open(loopback: bool) -> std::io::Result<Lan> {
        // SAFETY: a new descriptor of our own, checked and then owned.
        let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC, 0) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: just made.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let one: libc::c_int = 1;
        // More than one session of this computer may listen.
        // SAFETY: a valid descriptor and an int that lives through the call.
        unsafe { libc::setsockopt(fd.as_raw_fd(), libc::SOL_SOCKET, libc::SO_REUSEADDR, (&raw const one).cast(), 4) };
        let to = if loopback { GROUP } else { Ipv4Addr::UNSPECIFIED };
        let sa = libc::sockaddr_in { sin_family: libc::AF_INET as _, sin_port: PORT.to_be(), sin_addr: libc::in_addr { s_addr: u32::from(to).to_be() }, sin_zero: [0; 8] };
        // SAFETY: a sockaddr_in with its size.
        if unsafe { libc::bind(fd.as_raw_fd(), (&raw const sa).cast(), std::mem::size_of_val(&sa) as _) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        let sock = UdpSocket::from_std(fd.into())?;
        sock.set_broadcast(!loopback)?;
        sock.set_multicast_ttl_v4(1)?;
        sock.set_multicast_loop_v4(true)?;
        let l = Lan { sock, loopback };
        l.listen();
        Ok(l)
    }

    /// Listens on every network the computer is on now.
    pub fn listen(&self) {
        for (a, _) in self.networks() {
            // Refused when it listens there already.
            let _ = self.sock.join_multicast_v4(GROUP, a);
        }
    }

    fn networks(&self) -> Vec<(Ipv4Addr, Option<Ipv4Addr>)> {
        if self.loopback { vec![(Ipv4Addr::LOCALHOST, None)] } else { networks() }
    }

    /// Calls once on every network.
    pub async fn call(&self, secret: &[u8; 32], call: Call) {
        let (nonce, mut ct) = seal(&key(secret), b"", &encode(&call));
        let mut b = nonce.to_vec();
        b.append(&mut ct);
        for (a, all) in self.networks() {
            let from = libc::in_addr { s_addr: u32::from(a).to_be() };
            // SAFETY: a valid descriptor and an in_addr that lives through the call.
            unsafe { libc::setsockopt(self.sock.as_raw_fd(), libc::IPPROTO_IP, libc::IP_MULTICAST_IF, (&raw const from).cast(), std::mem::size_of_val(&from) as _) };
            let _ = self.sock.send_to(&b, SocketAddrV4::new(GROUP, PORT)).await;
            if let Some(all) = all {
                let _ = self.sock.send_to(&b, SocketAddrV4::new(all, PORT)).await;
            }
        }
    }

    /// The next packet that may be a call.
    pub async fn heard(&self) -> (Vec<u8>, SocketAddr) {
        let mut b = [0u8; 256];
        loop {
            match self.sock.recv_from(&mut b).await {
                Ok((n, from)) if n == SIZE => return (b[..n].to_vec(), from),
                Ok(_) => {}
                Err(_) => tokio::time::sleep(std::time::Duration::from_secs(1)).await,
            }
        }
    }
}

/// Nonce, id, port, flag and tag.
const SIZE: usize = 24 + 32 + 2 + 1 + 16;

/// Whose call this is, and where to connect; `None` when it is not sealed with `secret`.
pub fn read(secret: &[u8; 32], b: &[u8], from: SocketAddr) -> Option<(Call, SocketAddr)> {
    let (nonce, ct) = b.split_first_chunk::<24>()?;
    let c: Call = decode(&open(&key(secret), nonce, b"", ct).ok()?).ok()?;
    let port = u16::from_be_bytes(c.port);
    (port != 0).then(|| (c, SocketAddr::new(from.ip(), port)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_is_heard_by_who_has_the_key() {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
            let (a, b) = (Lan::open(true).unwrap(), Lan::open(true).unwrap());
            let c = Call::new(Id([7; 32]), 4000, true);
            a.call(&[1; 32], c).await;
            let got = async {
                loop {
                    let (p, from) = b.heard().await;
                    // (Other tests of this machine may call too.)
                    if let Some(x) = read(&[1; 32], &p, from) {
                        assert!(read(&[2; 32], &p, from).is_none());
                        assert!(!p.windows(8).any(|w| w == [7; 8]));
                        return x;
                    }
                }
            };
            let (heard, at) = tokio::time::timeout(std::time::Duration::from_secs(3), got).await.expect("heard");
            assert_eq!((heard, at), (c, "127.0.0.1:4000".parse().unwrap()));
        });
        assert!(read(&[1; 32], &[0; 20], "127.0.0.1:1".parse().unwrap()).is_none());
    }
}
