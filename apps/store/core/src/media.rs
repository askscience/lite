//! Icons and screenshots of a distribution's catalogue, also when the server has moved them.
//!
//! appstream-generator, which makes the media of Debian, Ubuntu and others, puts an app's
//! pictures under `<media>/<app>/<hash>/`, and the hash changes when it makes them again. A
//! stable release's catalogue is frozen and goes on naming the old folder: on Debian 13 no
//! address of it answers any more. The folder above still lists what there is now, so on
//! a 404 the current folder is looked up there and the same picture taken from it. What was
//! found is kept on disk, one small file an app: later pictures go straight to it.

use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, SystemTime};

use crate::fetch::{self, Miss};

/// How long a found folder is good, and how long there being none is.
const FOUND_AGE: Duration = Duration::from_secs(7 * 86400);
const NONE_AGE: Duration = Duration::from_secs(6 * 3600);
const MAX_LISTING: usize = 256 << 10;
/// Folders of one app looked into: there are two while the server cleans up.
const MAX_FOLDERS: usize = 4;
const MAX_NAMES: usize = 200;
/// How large an original screenshot (`_orig`) counts among the sizes to choose from.
const ORIGINAL: u32 = 1920;

/// An address with its parts: `<app><hash>/<rest>`, `app` ending in a slash.
struct Moved<'a> {
    app: &'a str,
    hash: &'a str,
    rest: &'a str,
}

fn is_hash(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn parts(url: &str) -> Option<Moved<'_>> {
    let host = url.find("://")? + 3;
    let mut at = host + url[host..].find('/')? + 1;
    while let Some(n) = url[at..].find('/') {
        let hash = &url[at..at + n];
        if is_hash(hash) {
            return Some(Moved { app: &url[..at], hash, rest: &url[at + n + 1..] });
        }
        at += n + 1;
    }
    None
}

/// The current folders of an app, each with the names of its screenshots once they were
/// needed. On disk a line a folder: the hash, then the names.
#[derive(Clone, Debug, Default, PartialEq)]
struct Now(Vec<(String, Option<Vec<String>>)>);

impl Now {
    /// The kept file, unless it is too old.
    fn read(path: &Path) -> Option<Now> {
        let age = SystemTime::now().duration_since(std::fs::metadata(path).ok()?.modified().ok()?).unwrap_or_default();
        let text = std::fs::read_to_string(path).ok()?;
        let now = Now(text
            .lines()
            .filter_map(|l| {
                let mut words = l.split(' ');
                let hash = words.next().filter(|h| is_hash(h))?;
                // "-": listed, and nothing in it.
                let names: Vec<String> = words.map(str::to_string).collect();
                Some((hash.to_string(), (!names.is_empty()).then(|| names.into_iter().filter(|n| is_picture(n)).collect())))
            })
            .collect());
        (age < if now.0.is_empty() { NONE_AGE } else { FOUND_AGE }).then_some(now)
    }

    fn write(&self, path: &Path) {
        let mut text = String::new();
        for (hash, names) in &self.0 {
            text.push_str(hash);
            match names {
                Some(n) if n.is_empty() => text.push_str(" -"),
                Some(n) => n.iter().for_each(|n| {
                    text.push(' ');
                    text.push_str(n);
                }),
                None => {}
            }
            text.push('\n');
        }
        let _ = path.parent().map(std::fs::create_dir_all);
        let tmp = path.with_extension("part");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }
}

/// A name a listing may give: a picture's, in that folder, and nothing else.
fn is_picture(name: &str) -> bool {
    let ok = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'@' | b'+');
    let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    name.len() < 128 && !name.starts_with('.') && name.bytes().all(ok) && matches!(ext, "png" | "jpg" | "jpeg" | "webp" | "avif")
}

/// What the links of a folder's page point at, only names directly in it.
fn links(html: &str) -> impl Iterator<Item = &str> {
    html.split("href=\"").skip(1).filter_map(|s| s.split_once('"')).map(|(n, _)| n)
}

/// The page that lists `folder` (ending in a slash), as text.
fn listing(folder: &str) -> Result<String, Miss> {
    fetch::fetch(folder, MAX_LISTING, true).map(|b| String::from_utf8_lossy(&b).into_owned())
}

fn folders(html: &str) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for h in links(html).filter_map(|n| n.strip_suffix('/')).filter(|n| is_hash(n)) {
        if v.len() < MAX_FOLDERS && !v.iter().any(|x| x == h) {
            v.push(h.to_string());
        }
    }
    v
}

/// The number of a screenshot and its width: `image-2_752x410@1.png` is (2, 752).
fn shot(name: &str) -> Option<(u32, u32)> {
    let (n, size) = name.strip_prefix("image-")?.split_once('_')?;
    let size = size.split(['.', '@']).next()?;
    let w = if size == "orig" { ORIGINAL } else { size.split_once('x')?.0.parse().ok()? };
    Some((n.parse().ok()?, w))
}

/// The screenshot among `names` that shows what `wanted` showed, nearest in width; of two
/// as near the larger.
fn nearest<'a>(names: &'a [String], wanted: &str) -> Option<&'a str> {
    let (n, w) = shot(wanted)?;
    names.iter().filter_map(|s| shot(s).filter(|x| x.0 == n).map(|x| (x.1.abs_diff(w), std::cmp::Reverse(x.1), s.as_str()))).min().map(|x| x.2)
}

/// Whoever holds one is the only one at work on its name, in this process.
pub struct Alone(String);

static BUSY: (Mutex<Vec<String>>, Condvar) = (Mutex::new(Vec::new()), Condvar::new());

/// Waits until nobody else is at work on `name` (a file about to be fetched).
pub fn alone(name: &str) -> Alone {
    let mut busy = BUSY.0.lock().unwrap_or_else(|e| e.into_inner());
    while busy.iter().any(|b| b == name) {
        busy = BUSY.1.wait(busy).unwrap_or_else(|e| e.into_inner());
    }
    busy.push(name.to_string());
    Alone(name.to_string())
}

impl Drop for Alone {
    fn drop(&mut self) {
        BUSY.0.lock().unwrap_or_else(|e| e.into_inner()).retain(|b| *b != self.0);
        BUSY.1.notify_all();
    }
}

fn kept(dir: &Path, app: &str) -> PathBuf {
    dir.join(format!("{:016x}", fetch::fnv(app.as_bytes())))
}

/// The picture at `url`, or where the server has it now. `dir`: where what was found is
/// kept.
pub fn get(dir: &Path, url: &str, max: usize) -> Result<Vec<u8>, Miss> {
    let Some(m) = parts(url).filter(|_| url.starts_with("http")) else { return fetch::fetch(url, max, false) };
    let path = kept(dir, m.app);
    // Moved already for another picture of the app: not asked for where it was.
    let known = Now::read(&path);
    if known.as_ref().is_none_or(|k| k.0.is_empty() || k.0.iter().any(|(h, _)| h == m.hash)) {
        match fetch::fetch(url, max, false) {
            Err(Miss::Gone(_)) => {}
            other => return other,
        }
    }
    // One lookup for the pictures of an app that are asked for at once.
    let mut one = Some(alone(m.app));
    let (mut now, fresh) = match Now::read(&path) {
        Some(n) => (n, false),
        None => (look(&path, m.app)?, true),
    };
    if !m.rest.starts_with("screenshots/") || now.0.iter().all(|x| x.1.is_some()) {
        // Nothing left to look up: the others may download beside this one.
        one = None;
    }
    let got = take(&path, &mut now, &m, max);
    if fresh || now.0.is_empty() || !matches!(got, Err(Miss::Gone(_))) {
        return got;
    }
    // What was kept is old too: made again since. Looked up once more, unless that says the same.
    let hashes = |n: &Now| n.0.iter().map(|x| x.0.clone()).collect::<Vec<_>>();
    let _one = one.unwrap_or_else(|| alone(m.app));
    let mut again = look(&path, m.app)?;
    if hashes(&again) == hashes(&now) {
        now.write(&path);
        return got;
    }
    take(&path, &mut again, &m, max)
}

/// Finds the folders of `app` and keeps them.
fn look(path: &Path, app: &str) -> Result<Now, Miss> {
    let now = match listing(app) {
        Ok(html) => Now(folders(&html).into_iter().map(|h| (h, None)).collect()),
        // No such app there, or a server that lists nothing.
        Err(Miss::Gone(_)) => Now::default(),
        Err(e) => return Err(e),
    };
    now.write(path);
    Ok(now)
}

/// The picture from one of the folders there are now.
fn take(path: &Path, now: &mut Now, m: &Moved, max: usize) -> Result<Vec<u8>, Miss> {
    let gone = || Err(Miss::Gone(format!("{}{}/{}: not there any more", m.app, m.hash, m.rest)));
    let wanted = m.rest.strip_prefix("screenshots/").filter(|n| shot(n).is_some());
    for i in 0..now.0.len() {
        let folder = format!("{}{}/", m.app, now.0[i].0);
        let Some(wanted) = wanted else {
            match fetch::fetch(&format!("{folder}{}", m.rest), max, false) {
                Err(Miss::Gone(_)) => continue,
                other => return other,
            }
        };
        // The sizes change with the hash: which there are is asked once.
        if now.0[i].1.is_none() {
            let names = match listing(&format!("{folder}screenshots/")) {
                Ok(html) => links(&html).filter(|n| is_picture(n)).take(MAX_NAMES).map(str::to_string).collect(),
                Err(Miss::Gone(_)) => Vec::new(),
                Err(e) => return Err(e),
            };
            now.0[i].1 = Some(names);
            now.write(path);
        }
        let Some(name) = now.0[i].1.as_deref().and_then(|n| nearest(n, wanted)) else { continue };
        match fetch::fetch(&format!("{folder}screenshots/{name}"), max, false) {
            Err(Miss::Gone(_)) => {}
            other => return other,
        }
    }
    gone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Write};
    use std::sync::Arc;

    const OLD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const NEW: &str = "0123456789abcdef0123456789abcdef";
    const NEWER: &str = "fedcba9876543210fedcba9876543210";

    type Pages = Arc<Mutex<HashMap<String, Vec<u8>>>>;

    /// A server of `pages` on this machine; returns its address and what it was asked for.
    fn serve(pages: Pages) -> (String, Arc<Mutex<Vec<String>>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/media", l.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = asked.clone();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let (pages, log) = (pages.clone(), log.clone());
                std::thread::spawn(move || {
                    let mut r = BufReader::new(s.try_clone().unwrap());
                    let mut s = s;
                    loop {
                        let mut line = String::new();
                        if r.read_line(&mut line).unwrap_or(0) == 0 {
                            return;
                        }
                        let path = line.split(' ').nth(1).unwrap_or("").to_string();
                        while r.read_line(&mut line).unwrap_or(0) > 2 {}
                        log.lock().unwrap().push(path.clone());
                        let page = pages.lock().unwrap().get(&path).cloned();
                        let (status, body) = match page {
                            Some(b) if b == b"BROKEN" => ("503 Busy", Vec::new()),
                            Some(b) => ("200 OK", b),
                            None => ("404 Not Found", Vec::new()),
                        };
                        let _ = s.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n", body.len()).as_bytes());
                        let _ = s.write_all(&body);
                    }
                });
            }
        });
        (base, asked)
    }

    fn folder(names: &[&str]) -> Vec<u8> {
        let mut s = String::from("<a href=\"?C=N;O=D\">Name</a><a href=\"/media/org/\">Parent Directory</a>");
        names.iter().for_each(|n| s.push_str(&format!("<a href=\"{n}\">{n}</a>")));
        s.into_bytes()
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lite-store-media-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn a_moved_app_is_found_once_and_kept() {
        let pages = Pages::default();
        let set = |k: &str, v: &[u8]| _ = pages.lock().unwrap().insert(format!("/media/org/App/{k}"), v.to_vec());
        set("", &folder(&[&format!("{NEW}/"), "../", "evil/", &format!("{NEW}/")]));
        set(&format!("{NEW}/icons/64x64/app.png"), b"icon");
        set(&format!("{NEW}/screenshots/"), &folder(&["image-1_224x126@1.png", "image-1_752x423@1.png", "image-1_orig.png", "image-2_752x410@1.png", "../image-2_624x351.png"]));
        set(&format!("{NEW}/screenshots/image-1_752x423@1.png"), b"first");
        set(&format!("{NEW}/screenshots/image-1_orig.png"), b"original");
        set(&format!("{NEW}/screenshots/image-2_752x410@1.png"), b"second");
        let (base, asked) = serve(pages.clone());
        let d = dir("moved");
        let url = |rest: &str| format!("{base}/org/App/{OLD}/{rest}");
        assert_eq!(get(&d, &url("icons/64x64/app.png"), 100).unwrap(), b"icon");
        assert_eq!(asked.lock().unwrap().len(), 3, "the old address, the listing, the new one");
        assert_eq!(get(&d, &url("icons/64x64/app.png"), 100).unwrap(), b"icon");
        assert_eq!(asked.lock().unwrap().len(), 4, "straight there");
        // Of another size now, and only a real name of that folder.
        assert_eq!(get(&d, &url("screenshots/image-1_624x351.png"), 100).unwrap(), b"first");
        assert_eq!(get(&d, &url("screenshots/image-1_orig.png"), 100).unwrap(), b"original");
        assert_eq!(get(&d, &url("screenshots/image-2_624x351.png"), 100).unwrap(), b"second");
        assert_eq!(asked.lock().unwrap().len(), 8, "one listing of the screenshots");
        assert!(matches!(get(&d, &url("screenshots/image-7_624x351.png"), 100), Err(Miss::Gone(_))));

        // Made again under a third name: looked up once more.
        let all: Vec<_> = pages.lock().unwrap().drain().collect();
        for (k, v) in all {
            pages.lock().unwrap().insert(k.replace(NEW, NEWER), String::from_utf8(v).unwrap().replace(NEW, NEWER).into_bytes());
        }
        assert_eq!(get(&d, &url("icons/64x64/app.png"), 100).unwrap(), b"icon");
        assert_eq!(get(&d, &url("screenshots/image-1_orig.png"), 100).unwrap(), b"original");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn what_is_nowhere_is_not_looked_for_again_and_a_busy_server_is() {
        let pages = Pages::default();
        let (base, asked) = serve(pages.clone());
        let d = dir("none");
        let url = format!("{base}/org/App/{OLD}/icons/64x64/app.png");
        assert!(matches!(get(&d, &url, 100), Err(Miss::Gone(_))));
        assert!(matches!(get(&d, &url, 100), Err(Miss::Gone(_))));
        assert_eq!(asked.lock().unwrap().iter().filter(|p| p.ends_with("App/")).count(), 1, "one listing");

        // An address that still answers is used as it is, with no listing.
        pages.lock().unwrap().insert(format!("/media/org/Here/{OLD}/icon.png"), b"here".to_vec());
        assert_eq!(get(&d, &format!("{base}/org/Here/{OLD}/icon.png"), 100).unwrap(), b"here");
        assert!(!asked.lock().unwrap().iter().any(|p| p.ends_with("Here/")));

        pages.lock().unwrap().insert("/media/org/Busy/".into(), b"BROKEN".to_vec());
        let busy = format!("{base}/org/Busy/{OLD}/icon.png");
        assert!(matches!(get(&d, &busy, 100), Err(Miss::Failed(_))));
        assert!(!kept(&d, &format!("{base}/org/Busy/")).exists(), "not kept as nothing");
        // Pictures asked for at once share the lookup.
        pages.lock().unwrap().insert("/media/org/Many/".into(), folder(&[&format!("{NEW}/")]));
        pages.lock().unwrap().insert(format!("/media/org/Many/{NEW}/icon.png"), b"many".to_vec());
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| assert_eq!(get(&d, &format!("{base}/org/Many/{OLD}/icon.png"), 100).unwrap(), b"many"));
            }
        });
        assert_eq!(asked.lock().unwrap().iter().filter(|p| p.ends_with("Many/")).count(), 1);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn addresses_and_names() {
        let u = format!("https://x.org/media/trixie/org/gimp/GIMP/{OLD}/screenshots/image-1_orig.png");
        let m = parts(&u).unwrap();
        assert_eq!((m.app, m.hash, m.rest), ("https://x.org/media/trixie/org/gimp/GIMP/", OLD, "screenshots/image-1_orig.png"));
        assert!(parts("https://x.org/a/b.png").is_none());
        assert!(parts(&format!("https://x.org/{}/b.png", OLD.to_uppercase())).is_none());
        for bad in ["../a.png", "a/b.png", ".png", "a.svg", "a b.png", "a.png?x", "%2e%2e.png"] {
            assert!(!is_picture(bad), "{bad}");
        }
        assert_eq!(shot("image-2_752x410@1.png"), Some((2, 752)));
        let names: Vec<String> = ["image-1_224x126.png", "image-1_1248x702.png", "image-1_orig.png"].map(String::from).to_vec();
        assert_eq!(nearest(&names, "image-1_1504x846@2.png"), Some("image-1_1248x702.png"));
        assert_eq!(nearest(&names, "image-1_orig.png"), Some("image-1_orig.png"));
        assert_eq!(nearest(&names, "image-2_orig.png"), None);
    }
}
