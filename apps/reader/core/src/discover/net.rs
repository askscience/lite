//! Network access for Discover: two HTTP clients, the address policy, capped
//! reads and streamed downloads.
//!
//! Address policy:
//! - Built-in sources (Project Gutenberg, Gutendex, Standard Ebooks) are
//!   fetched only on their own hosts ([`BUILTIN_HOSTS`]), through a client
//!   whose resolver drops loopback, private, link-local and unique-local
//!   addresses, and whose redirects must stay on those hosts. A built-in
//!   source can never be turned into a door into the local network.
//! - Catalogues the user added by URL may live on the LAN (a Calibre content
//!   server is the typical case), the same rule the Feeds plugin applies to
//!   feeds the user subscribes to by hand. A catalogue on a private address is
//!   fetched with the permissive client, but only on its own origin; a
//!   catalogue on a public address uses the public-only client like the
//!   built-ins, so a public feed cannot point the plugin at a LAN address.

use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use futures::StreamExt;
use reqwest::header::{ACCEPT, CONTENT_TYPE};
use tokio::io::AsyncWriteExt;

/// A generic client name; no user details leave the machine.
pub const USER_AGENT: &str = "LiteAura-Reader/0.1 (e-book reader; one book at a time on user request)";
/// Largest catalogue page or JSON answer.
pub const MAX_FEED: usize = 8 * 1024 * 1024;
/// Largest cover picture the proxy passes on.
pub const MAX_IMAGE: usize = 6 * 1024 * 1024;
/// Largest book download.
pub const MAX_BOOK: u64 = 200 * 1024 * 1024;

/// Hosts the built-in sources may be fetched from.
pub const BUILTIN_HOSTS: &[&str] = &["gutendex.com", "www.gutenberg.org", "gutenberg.org", "standardebooks.org"];

/// Loopback, private, link-local, unique-local, unspecified, CGNAT and
/// multicast addresses: everything that is not the public internet.
pub fn is_private_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || (o[0] == 100 && (o[1] & 0xc0) == 64)
                || o[0] == 0
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_private_ip(IpAddr::V4(v4));
            }
            let s0 = v6.segments()[0];
            v6.is_loopback() || v6.is_unspecified() || v6.is_multicast() || (s0 & 0xfe00) == 0xfc00 || (s0 & 0xffc0) == 0xfe80
        }
    }
}

/// Whether a URL names a private host by itself (an IP literal in a private
/// range, `localhost`, `*.local`, `*.lan`, `*.home.arpa`, or a bare name).
pub fn is_private_host(u: &url::Url) -> bool {
    match u.host() {
        Some(url::Host::Ipv4(ip)) => is_private_ip(IpAddr::V4(ip)),
        Some(url::Host::Ipv6(ip)) => is_private_ip(IpAddr::V6(ip)),
        Some(url::Host::Domain(d)) => {
            let d = d.trim_end_matches('.').to_ascii_lowercase();
            d == "localhost"
                || d.ends_with(".localhost")
                || d.ends_with(".local")
                || d.ends_with(".lan")
                || d.ends_with(".internal")
                || d.ends_with(".home.arpa")
                || !d.contains('.')
        }
        None => true,
    }
}

/// Whether the host resolves to (or is) a private address.
pub async fn resolves_private(u: &url::Url) -> bool {
    if is_private_host(u) {
        return true;
    }
    let Some(host) = u.host_str() else { return true };
    let port = u.port_or_known_default().unwrap_or(443);
    match tokio::net::lookup_host((host, port)).await {
        Ok(addrs) => addrs.into_iter().any(|a| is_private_ip(a.ip())),
        Err(_) => false,
    }
}

/// Parse an address: only http and https, with a host. `https://` is added
/// when the scheme is missing.
pub fn check_url(raw: &str) -> Result<url::Url, String> {
    let mut s = raw.trim().to_string();
    if s.is_empty() {
        return Err("empty address".into());
    }
    if let Some(rest) = s.strip_prefix("opds://") {
        s = format!("https://{rest}");
    } else if !s.contains("://") {
        s = format!("https://{s}");
    }
    let u = url::Url::parse(&s).map_err(|_| format!("not a valid address: {raw}"))?;
    if !matches!(u.scheme(), "http" | "https") {
        return Err("only http and https addresses are supported".into());
    }
    if u.host_str().unwrap_or("").is_empty() {
        return Err(format!("not a valid address: {raw}"));
    }
    Ok(u)
}

/// Whether `u` is on one of the built-in hosts.
pub fn is_builtin_host(u: &url::Url) -> bool {
    let h = u.host_str().unwrap_or("").to_ascii_lowercase();
    BUILTIN_HOSTS.contains(&h.as_str())
}

/// Same scheme, host and port.
pub fn same_origin(a: &url::Url, b: &url::Url) -> bool {
    a.scheme() == b.scheme() && a.host_str().map(str::to_ascii_lowercase) == b.host_str().map(str::to_ascii_lowercase) && a.port_or_known_default() == b.port_or_known_default()
}

/// A resolver that refuses private addresses (DNS rebinding included).
struct PublicOnly;

impl reqwest::dns::Resolve for PublicOnly {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0)).await?.filter(|a| !is_private_ip(a.ip())).collect();
            if addrs.is_empty() {
                return Err(format!("{host} resolves only to private addresses").into());
            }
            let it: reqwest::dns::Addrs = Box::new(addrs.into_iter());
            Ok(it)
        })
    }
}

fn builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(30))
}

/// The client for built-in sources and public catalogues: public addresses
/// only, redirects must stay public (and on the built-in hosts when they
/// started there).
pub fn public_client() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| {
        builder()
            .dns_resolver(Arc::new(PublicOnly))
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.previous().len() >= 8 {
                    return attempt.error("too many redirects");
                }
                let next = attempt.url().clone();
                if !matches!(next.scheme(), "http" | "https") || is_private_host(&next) {
                    return attempt.error("redirect to a refused address");
                }
                let started_builtin = attempt.previous().first().map(is_builtin_host).unwrap_or(false);
                if started_builtin && !is_builtin_host(&next) {
                    return attempt.error("redirect away from the source");
                }
                attempt.follow()
            }))
            .build()
            .unwrap_or_default()
    })
}

/// The client for a catalogue on the user's own network: redirects must
/// stay on the same origin.
pub fn lan_client() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| {
        builder()
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.previous().len() >= 8 {
                    return attempt.error("too many redirects");
                }
                let first = attempt.previous().first().cloned();
                match first {
                    Some(f) if same_origin(&f, attempt.url()) => attempt.follow(),
                    _ => attempt.error("redirect away from the catalogue"),
                }
            }))
            .build()
            .unwrap_or_default()
    })
}

/// How to reach a URL: which client, and the credentials to send.
#[derive(Clone, Default)]
pub struct Access {
    pub lan: bool,
    pub auth: Option<(String, String)>,
}

/// An English message for a failed request (shown to the user and the model).
pub fn describe(e: &reqwest::Error, url: &url::Url) -> String {
    let host = url.host_str().unwrap_or("the server");
    if e.is_timeout() {
        format!("{host} did not answer in time; try again later")
    } else if e.is_connect() {
        format!("could not reach {host} (offline, or blocked on this network)")
    } else if e.is_redirect() {
        format!("{host} redirected to an address that is not allowed")
    } else {
        format!("{host}: {e}")
    }
}

async fn send(url: &url::Url, access: &Access, accept: &str, timeout: Duration) -> Result<reqwest::Response, String> {
    if !access.lan && is_private_host(url) {
        return Err("private addresses are not fetched for this source".into());
    }
    let client = if access.lan { lan_client() } else { public_client() };
    let mut req = client.get(url.clone()).header(ACCEPT, accept).timeout(timeout);
    if let Some((user, pass)) = &access.auth {
        req = req.basic_auth(user, Some(pass));
    }
    let resp = req.send().await.map_err(|e| describe(&e, url))?;
    let status = resp.status();
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return Err(format!("{} needs a user name and password (HTTP {})", url.host_str().unwrap_or("the server"), status.as_u16()));
    }
    if !status.is_success() {
        return Err(format!("{} answered HTTP {}", url.host_str().unwrap_or("the server"), status.as_u16()));
    }
    Ok(resp)
}

/// Read a body, refusing more than `max` bytes.
pub async fn read_capped(resp: reqwest::Response, max: usize) -> Result<Vec<u8>, String> {
    if resp.content_length().is_some_and(|l| l as usize > max) {
        return Err("the answer is too large".into());
    }
    let mut out = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| e.to_string())?;
        if out.len() + chunk.len() > max {
            return Err("the answer is too large".into());
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// GET a catalogue page or JSON: `(bytes, final url, content type)`.
pub async fn fetch_text(url: &url::Url, access: &Access, accept: &str, timeout: Duration) -> Result<(Vec<u8>, url::Url, String), String> {
    let resp = send(url, access, accept, timeout).await?;
    let final_url = resp.url().clone();
    let ct = resp.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    Ok((read_capped(resp, MAX_FEED).await?, final_url, ct))
}

/// GET a cover picture: `(bytes, content type)`. SVG is refused.
pub async fn fetch_image(url: &url::Url, access: &Access) -> Result<(Vec<u8>, String), String> {
    let resp = send(url, access, "image/avif,image/webp,image/jpeg,image/png,image/*;q=0.8", Duration::from_secs(20)).await?;
    let ct = resp.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    if !ct.starts_with("image/") || ct.contains("svg") {
        return Err("not a picture".into());
    }
    Ok((read_capped(resp, MAX_IMAGE).await?, ct))
}

/// What a download produced.
#[derive(Debug)]
pub struct Downloaded {
    pub bytes: u64,
    pub content_type: String,
    pub final_url: url::Url,
    /// The file name the server suggested (`Content-Disposition`), if any.
    pub suggested_name: Option<String>,
}

/// Stream `url` into `dest`, at most `max` bytes, calling `progress(received,
/// total)` as it goes. The partial file is removed on failure.
pub async fn download_to(url: &url::Url, access: &Access, dest: &Path, max: u64, progress: &(dyn Fn(u64, Option<u64>) + Send + Sync)) -> Result<Downloaded, String> {
    let resp = send(url, access, "application/epub+zip,application/zip,*/*;q=0.5", Duration::from_secs(600)).await?;
    let total = resp.content_length();
    if total.is_some_and(|t| t > max) {
        return Err(format!("the book is too large ({} MB max)", max / (1024 * 1024)));
    }
    let final_url = resp.url().clone();
    let ct = resp.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    let suggested_name = resp
        .headers()
        .get(reqwest::header::CONTENT_DISPOSITION)
        .and_then(|v| v.to_str().ok())
        .and_then(disposition_name);
    let result = async {
        let mut file = tokio::fs::File::create(dest).await.map_err(|e| format!("cannot write the book: {e}"))?;
        let mut received: u64 = 0;
        let mut stream = resp.bytes_stream();
        progress(0, total);
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| describe(&e, url))?;
            received += chunk.len() as u64;
            if received > max {
                return Err(format!("the book is too large ({} MB max)", max / (1024 * 1024)));
            }
            file.write_all(&chunk).await.map_err(|e| format!("cannot write the book: {e}"))?;
            progress(received, total);
        }
        file.flush().await.map_err(|e| format!("cannot write the book: {e}"))?;
        Ok(received)
    }
    .await;
    match result {
        Ok(bytes) => Ok(Downloaded { bytes, content_type: ct, final_url, suggested_name }),
        Err(e) => {
            let _ = tokio::fs::remove_file(dest).await;
            Err(e)
        }
    }
}

/// The `filename` of a `Content-Disposition` header.
pub fn disposition_name(v: &str) -> Option<String> {
    for part in v.split(';').map(str::trim) {
        if let Some(rest) = part.strip_prefix("filename*=") {
            let rest = rest.trim_matches('"');
            let value = rest.split_once("''").map(|(_, v)| v).unwrap_or(rest);
            let decoded = crate::book::percent_decode(value);
            if !decoded.is_empty() {
                return Some(decoded);
            }
        }
    }
    for part in v.split(';').map(str::trim) {
        if let Some(rest) = part.strip_prefix("filename=") {
            let name = rest.trim_matches('"').trim();
            if !name.is_empty() {
                return Some(name.to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_address_policy() {
        let p = |s: &str| is_private_host(&check_url(s).unwrap());
        assert!(p("http://127.0.0.1/x"));
        assert!(p("http://10.0.0.5:8080/opds"));
        assert!(p("http://192.168.1.20:8080/opds"));
        assert!(p("http://172.16.3.4/"));
        assert!(p("http://169.254.1.1/"));
        assert!(p("http://100.64.0.1/"));
        assert!(p("http://[::1]/"));
        assert!(p("http://[fd00::1]/"));
        assert!(p("http://[fe80::1]/"));
        assert!(p("http://[::ffff:192.168.0.1]/"));
        assert!(p("http://localhost:8080/"));
        assert!(p("http://calibre.local/"));
        assert!(p("http://nas/opds"));
        assert!(!p("https://standardebooks.org/feeds"));
        assert!(!p("https://8.8.8.8/"));
        assert!(check_url("ftp://x.org/a").is_err());
        assert!(check_url("file:///etc/passwd").is_err());
        assert_eq!(check_url("opds://example.org/cat").unwrap().as_str(), "https://example.org/cat");
        assert!(is_builtin_host(&check_url("https://www.gutenberg.org/ebooks/1.epub3.images").unwrap()));
        assert!(!is_builtin_host(&check_url("https://gutenberg.org.evil.com/").unwrap()));
        assert!(same_origin(&check_url("http://h:8080/a").unwrap(), &check_url("http://h:8080/b?c").unwrap()));
        assert!(!same_origin(&check_url("http://h:8080/a").unwrap(), &check_url("http://h:8081/a").unwrap()));
    }

    #[tokio::test]
    async fn builtin_client_refuses_private_targets() {
        // A literal private address never leaves the policy check.
        let u = check_url("http://127.0.0.1:9/x").unwrap();
        let err = fetch_text(&u, &Access::default(), "*/*", Duration::from_secs(2)).await.unwrap_err();
        assert!(err.contains("private"), "{err}");
        // `localhost` resolves to loopback: the resolver refuses it.
        let u = check_url("http://localhost.:9/x").unwrap();
        assert!(fetch_text(&u, &Access::default(), "*/*", Duration::from_secs(2)).await.is_err());
    }

    #[test]
    fn content_disposition() {
        assert_eq!(disposition_name("attachment; filename=\"a b.epub\"").as_deref(), Some("a b.epub"));
        assert_eq!(disposition_name("attachment; filename*=UTF-8''Citt%C3%A0.epub").as_deref(), Some("Città.epub"));
        assert_eq!(disposition_name("inline"), None);
    }
}
