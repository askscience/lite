//! One file from the network to the disk, whole or not at all.
//!
//! The bytes go to `<file>.part`, which stays when the download is paused or
//! breaks and is continued with a `Range` request, also after a restart. The
//! file takes its name only when its size and SHA-256 are the ones known
//! before the download. Only https, only the hosts in [`HOSTS`], through
//! redirects too; a Hugging Face token goes to huggingface.co alone. The disk
//! is looked at before and during.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use reqwest::blocking::{Client, Response};
use reqwest::header::{AUTHORIZATION, CONTENT_RANGE, LOCATION, RANGE};
use sha2::{Digest, Sha256};

use super::fit::DISK_KEEP;
use super::jobs::Want;
use super::Failure;
use crate::url::Url;

/// Where downloads may come from (a leading dot: every host under it).
pub const HOSTS: [&str; 7] = ["huggingface.co", ".huggingface.co", ".hf.co", "github.com", ".githubusercontent.com", "launchpad.net", "launchpadlibrarian.net"];

pub type Fail = (Failure, String);

/// How far it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Reading what is already there: bytes read.
    Checking(u64),
    /// Bytes on the disk.
    Got(u64),
}

/// Disk space left alone; tests ask for more than there is.
fn keep() -> u64 {
    std::env::var("LITE_MODELS_DISK_KEEP").ok().and_then(|v| v.parse().ok()).unwrap_or(DISK_KEEP)
}

/// `url` may be asked, given that the download began at `first`. A download
/// that began on this computer (the tests' server) stays on it.
pub fn allowed(first: &str, url: &str) -> bool {
    let (Some(a), Some(u)) = (Url::parse(first), Url::parse(url)) else { return false };
    if a.is_loopback() {
        return u.is_loopback();
    }
    u.scheme == "https" && u.port_or_default() == 443 && HOSTS.iter().any(|h| if h.starts_with('.') { u.host.ends_with(h) } else { u.host == *h })
}

/// The next address of a redirect.
fn joined(from: &str, to: &str) -> Option<String> {
    if to.contains("://") {
        return Some(to.to_string());
    }
    let u = Url::parse(from)?;
    let port = u.port.map(|p| format!(":{p}")).unwrap_or_default();
    to.starts_with('/').then(|| format!("{}://{}{port}{to}", u.scheme, u.host))
}

pub fn client() -> Result<Client, Fail> {
    Client::builder()
        .connect_timeout(Duration::from_secs(20))
        // For each read, not for the whole file.
        .timeout(Duration::from_secs(60))
        .user_agent("lite-ai")
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| (Failure::Network, e.without_url().to_string()))
}

/// GET through allowed redirects, from byte `at`.
fn ask(client: &Client, url: &str, token: &str, at: u64) -> Result<Response, Fail> {
    let home = Url::parse(url).map(|u| u.host).unwrap_or_default();
    let mut now = url.to_string();
    for _ in 0..8 {
        if !allowed(url, &now) {
            return Err((Failure::Host, crate::url::host_of(&now)));
        }
        let mut r = client.get(&now);
        if at > 0 {
            r = r.header(RANGE, format!("bytes={at}-"));
        }
        let host = Url::parse(&now).map(|u| u.host).unwrap_or_default();
        // The token is Hugging Face's and stays with it: not to its storage, not elsewhere.
        if !token.is_empty() && host == home && (home == "huggingface.co" || home.starts_with("127.")) {
            let mut v = reqwest::header::HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| (Failure::Denied, "the token holds a character it may not".to_string()))?;
            v.set_sensitive(true);
            r = r.header(AUTHORIZATION, v);
        }
        let resp = r.send().map_err(|e| (Failure::Network, e.without_url().to_string()))?;
        if !resp.status().is_redirection() {
            return Ok(resp);
        }
        now = resp.headers().get(LOCATION).and_then(|l| l.to_str().ok()).and_then(|l| joined(&now, l)).ok_or((Failure::Network, "a redirect to nowhere".to_string()))?;
    }
    Err((Failure::Network, "too many redirects".into()))
}

fn io(e: std::io::Error) -> Fail {
    // ENOSPC, EDQUOT.
    let full = matches!(e.raw_os_error(), Some(28 | 122));
    (if full { Failure::Disk } else { Failure::Network }, e.to_string())
}

fn hex(h: Sha256) -> String {
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

pub fn part_of(to: &Path) -> PathBuf {
    let mut s = to.as_os_str().to_os_string();
    s.push(".part");
    PathBuf::from(s)
}

/// Bytes of `w` already on the disk.
pub fn have(w: &Want) -> u64 {
    let len = |p: &Path| fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    match len(&w.to) {
        n if n == w.size => n,
        _ => len(&part_of(&w.to)).min(w.size),
    }
}

/// Feeds a file to `h`, telling the bytes read.
fn hash_into(path: &Path, h: &mut Sha256, tell: &mut dyn FnMut(Step), stop: &dyn Fn() -> bool) -> Result<u64, Fail> {
    let mut f = File::open(path).map_err(io)?;
    let mut buf = vec![0u8; 1 << 20];
    let mut n = 0;
    loop {
        if stop() {
            return Err((Failure::Stopped, String::new()));
        }
        match f.read(&mut buf).map_err(io)? {
            0 => return Ok(n),
            k => {
                h.update(&buf[..k]);
                n += k as u64;
                tell(Step::Checking(n));
            }
        }
    }
}

/// A file has this SHA-256.
pub fn is(path: &Path, sha256: &str, tell: &mut dyn FnMut(Step), stop: &dyn Fn() -> bool) -> Result<bool, Fail> {
    let mut h = Sha256::new();
    hash_into(path, &mut h, tell, stop)?;
    Ok(hex(h).eq_ignore_ascii_case(sha256))
}

fn room(w: &Want, have: u64) -> Result<(), Fail> {
    room_for(&w.to, w.size - have.min(w.size))
}

/// `bytes` more fit on the disk of `to`, with some left.
pub fn room_for(to: &Path, bytes: u64) -> Result<(), Fail> {
    let free = crate::strata::disk_free(to);
    let need = bytes.saturating_add(keep());
    if free < need {
        return Err((Failure::Disk, format!("{:.1} GB more needed", (need - free) as f64 / 1e9)));
    }
    Ok(())
}

/// How many times in a row a broken connection is tried again without a new
/// byte, and the wait before the first of them.
#[derive(Clone, Copy, Debug)]
pub struct Patience {
    pub tries: u32,
    pub wait: Duration,
}

impl Default for Patience {
    fn default() -> Self {
        Patience { tries: 8, wait: Duration::from_secs(1) }
    }
}

/// Fetches `w`, continuing what is there. Blocks until it is whole, `stop`
/// says so (what came stays) or it fails.
pub fn fetch(client: &Client, w: &Want, token: &str, patience: Patience, tell: &mut dyn FnMut(Step), stop: &dyn Fn() -> bool) -> Result<(), Fail> {
    if !allowed(&w.url, &w.url) {
        return Err((Failure::Host, crate::url::host_of(&w.url)));
    }
    if fs::metadata(&w.to).is_ok_and(|m| m.len() == w.size) && is(&w.to, &w.sha256, tell, stop)? {
        return Ok(());
    }
    if let Some(d) = w.to.parent() {
        fs::create_dir_all(d).map_err(io)?;
    }
    let part = part_of(&w.to);
    if fs::metadata(&part).is_ok_and(|m| m.len() > w.size) {
        fs::remove_file(&part).map_err(io)?;
    }
    let mut h = Sha256::new();
    let mut done = if part.exists() { hash_into(&part, &mut h, tell, stop)? } else { 0 };
    room(w, done)?;
    tell(Step::Got(done));
    let mut out = OpenOptions::new().create(true).append(true).open(&part).map_err(io)?;
    let mut buf = vec![0u8; 256 * 1024];
    let mut tries = 0;
    let mut looked = done;
    while done < w.size {
        if stop() {
            return Err((Failure::Stopped, String::new()));
        }
        let broken = match ask(client, &w.url, token, done) {
            Err((Failure::Network, e)) => e,
            Err(e) => return Err(e),
            Ok(mut r) => {
                let status = r.status().as_u16();
                match status {
                    200 | 206 => {
                        let from = r.headers().get(CONTENT_RANGE).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("bytes ")?.split('-').next()?.parse::<u64>().ok());
                        if done > 0 && (status == 200 || from != Some(done)) {
                            // It cannot continue: from the start.
                            out.set_len(0).map_err(io)?;
                            h = Sha256::new();
                            done = 0;
                            looked = 0;
                            if status == 206 {
                                continue;
                            }
                        }
                        loop {
                            if stop() {
                                let _ = out.sync_all();
                                return Err((Failure::Stopped, String::new()));
                            }
                            match r.read(&mut buf) {
                                Ok(0) => break "the connection ended early".to_string(),
                                Ok(n) => {
                                    // More than promised is not what was asked for.
                                    if done + n as u64 > w.size {
                                        drop(out);
                                        let _ = fs::remove_file(&part);
                                        return Err((Failure::Checksum, "longer than it should be".into()));
                                    }
                                    out.write_all(&buf[..n]).map_err(io)?;
                                    h.update(&buf[..n]);
                                    done += n as u64;
                                    tries = 0;
                                    tell(Step::Got(done));
                                    if done == w.size {
                                        break String::new();
                                    }
                                    if done - looked >= 64 << 20 {
                                        looked = done;
                                        room(w, done)?;
                                    }
                                }
                                Err(e) => break e.to_string(),
                            }
                        }
                    }
                    401 | 403 => return Err((Failure::Denied, format!("HTTP {status}"))),
                    404 | 410 => return Err((Failure::Gone, format!("HTTP {status}"))),
                    416 => {
                        out.set_len(0).map_err(io)?;
                        h = Sha256::new();
                        done = 0;
                        looked = 0;
                        "HTTP 416".into()
                    }
                    _ => format!("HTTP {status}"),
                }
            }
        };
        if done == w.size {
            break;
        }
        tries += 1;
        if tries > patience.tries {
            return Err((Failure::Network, broken));
        }
        let mut left = patience.wait * (1 << (tries - 1).min(5));
        while left > Duration::ZERO && !stop() {
            let nap = left.min(Duration::from_millis(200));
            std::thread::sleep(nap);
            left -= nap;
        }
    }
    out.sync_all().map_err(io)?;
    drop(out);
    let got = hex(h);
    if !got.eq_ignore_ascii_case(&w.sha256) {
        let _ = fs::remove_file(&part);
        return Err((Failure::Checksum, format!("expected {}, got {got}", w.sha256)));
    }
    fs::rename(&part, &w.to).map_err(io)
}

/// SHA-256 of some bytes, for the tests.
#[cfg(test)]
pub fn sha(b: &[u8]) -> String {
    hex(Sha256::new_with_prefix(b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Files;

    const FAST: Patience = Patience { tries: 3, wait: Duration::from_millis(5) };

    fn want(s: &Files, dir: &Path, data: &[u8]) -> Want {
        Want { url: format!("{}/m.gguf", s.url()), sha256: sha(data), size: data.len() as u64, to: dir.join("m.gguf") }
    }

    fn data() -> Vec<u8> {
        (0..3_000_000u32).map(|i| (i * 7 % 251) as u8).collect()
    }

    fn go(w: &Want, stop: &dyn Fn() -> bool) -> (Result<(), Fail>, Vec<Step>) {
        let mut steps = Vec::new();
        let r = fetch(&client().unwrap(), w, "", FAST, &mut |s| steps.push(s), stop);
        (r, steps)
    }

    #[test]
    fn a_broken_download_goes_on_where_it_was() {
        let d = data();
        let s = Files::start(vec![("/m.gguf", d.clone())]);
        // The connection drops after a million bytes, twice.
        s.cut(1_000_000, 2);
        let dir = tempfile::tempdir().unwrap();
        let w = want(&s, dir.path(), &d);
        go(&w, &|| false).0.unwrap();
        assert_eq!(fs::read(&w.to).unwrap(), d);
        assert!(!part_of(&w.to).exists());
        assert_eq!(s.ranges(), [None, Some(1_000_000), Some(2_000_000)]);
        // It is there now: nothing is asked again.
        let (r, steps) = go(&w, &|| false);
        r.unwrap();
        assert!(s.ranges().len() == 3 && steps.iter().all(|s| matches!(s, Step::Checking(_))));
        // A server that never gives the rest is given up, the start stays.
        fs::remove_file(&w.to).unwrap();
        s.cut(0, u32::MAX);
        assert_eq!(go(&w, &|| false).0.unwrap_err().0, Failure::Network);
    }

    #[test]
    fn a_stop_keeps_what_came_and_a_restart_continues() {
        let d = data();
        let s = Files::start(vec![("/m.gguf", d.clone())]);
        let dir = tempfile::tempdir().unwrap();
        let w = want(&s, dir.path(), &d);
        let n = std::cell::Cell::new(0);
        let r = go(&w, &|| {
            n.set(n.get() + 1);
            n.get() > 4
        });
        assert_eq!(r.0.unwrap_err().0, Failure::Stopped);
        let had = fs::metadata(part_of(&w.to)).unwrap().len();
        assert!(had > 0 && had < d.len() as u64 && have(&w) == had);
        // Another process, later.
        go(&w, &|| false).0.unwrap();
        assert_eq!(fs::read(&w.to).unwrap(), d);
        assert_eq!(s.ranges().last(), Some(&Some(had)));
        // A server without ranges starts over.
        fs::rename(&w.to, part_of(&w.to)).unwrap();
        OpenOptions::new().write(true).open(part_of(&w.to)).unwrap().set_len(1000).unwrap();
        s.no_ranges();
        go(&w, &|| false).0.unwrap();
        assert_eq!(fs::read(&w.to).unwrap(), d);
    }

    #[test]
    fn a_wrong_checksum_leaves_nothing() {
        let d = data();
        let s = Files::start(vec![("/m.gguf", d.clone())]);
        let dir = tempfile::tempdir().unwrap();
        let w = Want { sha256: "0".repeat(64), ..want(&s, dir.path(), &d) };
        assert_eq!(go(&w, &|| false).0.unwrap_err().0, Failure::Checksum);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        // A start that was damaged on the disk is found out too.
        let w = want(&s, dir.path(), &d);
        fs::write(part_of(&w.to), vec![9u8; 5000]).unwrap();
        assert_eq!(go(&w, &|| false).0.unwrap_err().0, Failure::Checksum);
        go(&w, &|| false).0.unwrap();
        // A longer answer than promised.
        let w = Want { size: 100, to: dir.path().join("short"), ..w };
        assert_eq!(go(&w, &|| false).0.unwrap_err().0, Failure::Checksum);
    }

    #[test]
    fn a_full_disk_is_told_before_the_first_byte() {
        let s = Files::start(vec![("/m.gguf", vec![1; 10])]);
        let dir = tempfile::tempdir().unwrap();
        let w = Want { size: 1 << 60, ..want(&s, dir.path(), &[1; 10]) };
        let (r, _) = go(&w, &|| false);
        assert_eq!(r.unwrap_err().0, Failure::Disk);
        assert!(s.ranges().is_empty());
        assert_eq!(io(std::io::Error::from_raw_os_error(28)).0, Failure::Disk);
    }

    #[test]
    fn only_the_named_hosts_and_the_token_stays_home() {
        let hf = "https://huggingface.co/a/b/resolve/main/x.gguf";
        for ok in ["https://us.aws.cdn.hf.co/x", "https://cas-bridge.xethub.hf.co/x", "https://cdn-lfs.huggingface.co/x", hf] {
            assert!(allowed(hf, ok), "{ok}");
        }
        for bad in ["http://huggingface.co/x", "https://evilhuggingface.co/x", "https://hf.co.evil.com/x", "https://huggingface.co:444/x", "http://127.0.0.1/x", "file:///etc/passwd"] {
            assert!(!allowed(hf, bad), "{bad}");
        }
        let d = b"weights".to_vec();
        let s = Files::start(vec![("/m.gguf", d.clone())]);
        let dir = tempfile::tempdir().unwrap();
        // Another name of this computer stands for the storage behind a redirect.
        let far = s.url().replace("127.0.0.1", "localhost");
        s.redirect("/go", format!("{far}/m.gguf"));
        let w = Want { url: format!("{}/go", s.url()), ..want(&s, dir.path(), &d) };
        fetch(&client().unwrap(), &w, "hf_secret", FAST, &mut |_| {}, &|| false).unwrap();
        let heads = s.heads();
        assert!(heads[0].contains("hf_secret") && !heads[1].contains("hf_secret"), "{}", heads.len());
        // A model behind terms.
        s.deny("/closed");
        let w = Want { url: format!("{}/closed", s.url()), to: dir.path().join("c"), ..w };
        assert_eq!(go(&w, &|| false).0.unwrap_err().0, Failure::Denied);
        // A redirect off this computer is not followed.
        s.redirect("/away", "https://example.com/m.gguf".into());
        let w = Want { url: format!("{}/away", s.url()), ..w };
        assert_eq!(go(&w, &|| false).0.unwrap_err().0, Failure::Host);
    }
}
