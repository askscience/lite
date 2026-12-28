//! Which addresses a feed may lead to.
//!
//! What a feed names (articles, pictures, episodes) and where a server sends
//! a request on are the choice of whoever writes the feed: they must not reach
//! this computer or the home network. A feed that is itself at home, because
//! the user added it, may name what is at home.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::redirect::Policy;
use reqwest::Client;

/// A generic client name; no user details leave the machine.
const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) Lite-Feeds/0.1";
const REDIRECTS: usize = 8;
/// How long the answer about a feed's own name is kept.
const KEPT: Duration = Duration::from_secs(600);

/// An address of this computer, of a local or private network, or of no one.
pub fn is_private_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_multicast()
                || o[0] == 0
                || (o[0] == 100 && (64..128).contains(&o[1]))
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_unique_local()
                || v6.is_multicast()
                || (s[0] & 0xffc0) == 0xfe80
                || v6.to_ipv4_mapped().is_some_and(|v4| is_private_ip(v4.into()))
                // An IPv4 address behind a translator (NAT64).
                || (s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] && is_private_ip(IpAddr::from([(s[6] >> 8) as u8, s[6] as u8, (s[7] >> 8) as u8, s[7] as u8])))
        }
    }
}

/// A name that only means something at home.
fn is_local_name(name: &str) -> bool {
    let n = name.trim_end_matches('.').to_ascii_lowercase();
    !n.contains('.') || [".localhost", ".local", ".lan", ".home", ".internal", ".home.arpa", ".ts.net"].iter().any(|e| n.ends_with(e))
}

/// An address that says by itself that it is private.
pub fn is_private_host(u: &url::Url) -> bool {
    match u.host() {
        Some(url::Host::Ipv4(ip)) => is_private_ip(ip.into()),
        Some(url::Host::Ipv6(ip)) => is_private_ip(ip.into()),
        Some(url::Host::Domain(d)) => is_local_name(d),
        None => true,
    }
}

/// The hosts of the system's proxies: they are the user's, wherever they are.
fn proxies() -> &'static [String] {
    static P: OnceLock<Vec<String>> = OnceLock::new();
    P.get_or_init(|| {
        ["http_proxy", "https_proxy", "all_proxy", "HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"]
            .iter()
            .filter_map(|k| std::env::var(k).ok())
            .filter_map(|v| url::Url::parse(&if v.contains("://") { v } else { format!("http://{v}") }).ok()?.host_str().map(str::to_ascii_lowercase))
            .collect()
    })
}

/// Resolves names to public addresses only, except for `own`.
struct Public {
    own: Option<String>,
}

impl Resolve for Public {
    fn resolve(&self, name: Name) -> Resolving {
        let name = name.as_str().to_ascii_lowercase();
        let free = self.own.as_ref() == Some(&name) || proxies().contains(&name);
        Box::pin(async move {
            let found: Vec<SocketAddr> = tokio::net::lookup_host((name.as_str(), 0)).await?.filter(|a| free || !is_private_ip(a.ip())).collect();
            if found.is_empty() {
                return Err(format!("{name} is not on the internet").into());
            }
            Ok(Box::new(found.into_iter()) as Addrs)
        })
    }
}

fn builder() -> reqwest::ClientBuilder {
    Client::builder().user_agent(USER_AGENT).timeout(Duration::from_secs(25)).connect_timeout(Duration::from_secs(10))
}

/// Follows a server to public addresses only; to `own` over https.
fn follow(own: Option<String>) -> Policy {
    Policy::custom(move |a| {
        if a.previous().len() > REDIRECTS {
            return a.error("too many redirects");
        }
        let plain_own = a.url().scheme() != "https" && own.is_some() && a.url().host_str() == own.as_deref();
        if is_private_host(a.url()) || plain_own {
            return a.error("the server sends to a private address");
        }
        a.follow()
    })
}

/// Reaches public addresses only, and the one name `own` where it is, if over
/// https: there the certificate says that the server is really its own.
fn public(own: Option<String>) -> Client {
    // A client without the checks is never handed out: failing to build is a bug.
    builder().redirect(follow(own.clone())).dns_resolver(Arc::new(Public { own })).build().expect("an http client")
}

/// The client for what nobody at home vouches for.
pub fn client() -> &'static Client {
    static C: OnceLock<Client> = OnceLock::new();
    C.get_or_init(|| public(None))
}

fn home() -> &'static Client {
    static C: OnceLock<Client> = OnceLock::new();
    C.get_or_init(|| builder().redirect(Policy::limited(REDIRECTS)).build().expect("an http client"))
}

/// The client for a feed at `from`, and whether private addresses are fine.
async fn client_of(from: &str) -> (Client, bool) {
    let Ok(u) = url::Url::parse(from) else { return (client().clone(), false) };
    if is_private_host(&u) {
        return (home().clone(), true);
    }
    let (Some(url::Host::Domain(name)), "https") = (u.host(), u.scheme()) else { return (client().clone(), false) };
    // A server at home with a name of its own on the internet.
    static OWN: OnceLock<Mutex<HashMap<String, (Instant, Option<Client>)>>> = OnceLock::new();
    let own = OWN.get_or_init(Default::default);
    let name = name.to_string();
    if let Some((at, c)) = own.lock().unwrap_or_else(|e| e.into_inner()).get(&name) {
        if at.elapsed() < KEPT {
            return (c.clone().unwrap_or_else(|| client().clone()), false);
        }
    }
    let at_home = tokio::net::lookup_host((name.as_str(), 443)).await.is_ok_and(|mut a| a.any(|a| is_private_ip(a.ip())));
    let made = at_home.then(|| public(Some(name.clone())));
    own.lock().unwrap_or_else(|e| e.into_inner()).insert(name, (Instant::now(), made.clone()));
    (made.unwrap_or_else(|| client().clone()), false)
}

/// Whether what the feed (or page) at `from` names may be fetched.
pub fn allowed(from: &str, u: &url::Url) -> bool {
    !is_private_host(u) || url::Url::parse(from).is_ok_and(|f| is_private_host(&f))
}

/// A request for `url`, named by the feed at `from` (itself, for the feed).
pub async fn get(from: &str, url: &str) -> Result<reqwest::RequestBuilder, String> {
    let u = crate::fetch::check_url(url)?;
    let (client, home) = client_of(from).await;
    if !home && is_private_host(&u) {
        return Err("this feed names a private address".into());
    }
    Ok(client.get(u))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn private_addresses_are_told_in_every_spelling() {
        let private = |s: &str| is_private_host(&url::Url::parse(s).unwrap());
        for s in [
            "http://127.0.0.1/", "http://2130706433/", "http://0x7f.1/", "http://192.168.1.1/", "http://10.0.0.1/", "http://169.254.169.254/", "http://100.100.1.1/",
            "http://0.0.0.0/", "http://[::1]/", "http://[::ffff:192.168.1.1]/", "http://[fe80::1]/", "http://[fd00::1]/", "http://[64:ff9b::c0a8:101]/",
            "http://localhost/", "http://localhost./", "http://router/", "http://nas.local/", "http://fritz.lan/",
        ] {
            assert!(private(s), "{s}");
        }
        for s in ["https://example.com/", "http://93.184.216.34/", "http://100.128.0.1/", "http://[2606:2800:220:1::1]/", "https://local.example.com/"] {
            assert!(!private(s), "{s}");
        }
    }

    /// A server on this computer that sends everything on to `to`; the paths it was asked.
    fn server(to: &'static str) -> (u16, Arc<Mutex<Vec<String>>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (port, seen) = (l.local_addr().unwrap().port(), Arc::new(Mutex::new(Vec::new())));
        let log = seen.clone();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { continue };
                let mut b = [0u8; 2048];
                let n = s.read(&mut b).unwrap_or(0);
                let path = String::from_utf8_lossy(&b[..n]).split(' ').nth(1).unwrap_or("").to_string();
                let head = if path == "/start" { format!("302 Found\r\nLocation: {to}") } else { "200 OK".into() };
                log.lock().unwrap().push(path);
                let _ = write!(s, "HTTP/1.1 {head}\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
            }
        });
        (port, seen)
    }

    /// The public client, told that `name` is this computer: a stand-in for a public server.
    fn with(name: &str, port: u16) -> Client {
        builder().redirect(follow(None)).resolve(name, SocketAddr::from(([127, 0, 0, 1], port))).build().unwrap()
    }

    #[tokio::test]
    async fn a_name_that_leads_home_is_refused() {
        // `localhost.` as a name is caught before; the resolver itself:
        let r = Public { own: None }.resolve("localhost".parse().unwrap()).await;
        assert!(r.is_err());
        let r = Public { own: Some("localhost".into()) }.resolve("localhost".parse().unwrap()).await;
        assert!(r.is_ok());
    }

    #[tokio::test]
    async fn a_public_server_cannot_send_home() {
        let (port, seen) = server("/secret");
        // The same server under a public name may send on to itself...
        let r = with("feeds.example", port).get(format!("http://feeds.example:{port}/start")).send().await.unwrap();
        assert!(r.status().is_success());
        assert_eq!(*seen.lock().unwrap(), ["/start", "/secret"]);
        // ...not to an address at home.
        let (door, router) = server("/");
        let to: &'static str = Box::leak(format!("http://127.0.0.1:{door}/router").into_boxed_str());
        let (port, seen) = server(to);
        let name = format!("feeds.example:{port}");
        let r = with("feeds.example", port).get(format!("http://{name}/start")).send().await;
        assert!(r.is_err());
        assert_eq!((seen.lock().unwrap().len(), router.lock().unwrap().len()), (1, 0), "the router was never asked");
    }

    #[tokio::test]
    async fn only_a_feed_at_home_names_what_is_at_home() {
        let (port, seen) = server("/");
        let door = format!("http://127.0.0.1:{port}/picture");
        assert!(get("https://93.184.216.34/rss", &door).await.is_err());
        assert!(get("", &door).await.is_err());
        assert!(seen.lock().unwrap().is_empty());
        let r = get(&format!("http://127.0.0.1:{port}/rss"), &door).await.unwrap().send().await.unwrap();
        assert!(r.status().is_success());
    }
}
