//! What the computer has to say on the first screen: the sound and light keys, headphones,
//! a stick, what the player plays, and which light belongs to whom. A thread of its own waits for the devices; it
//! sleeps until the kernel or the mixer has something.

use std::io::Read;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::time::Duration;

use lite_core::bus;
use lite_core::system::Backlight;
use lite_sys::mixer::{Mixer, Target};
use lite_thread_core::Open;
use lite_ui::i18n::{t, tf};
use lite_ui::scene::Scene;

use crate::day::{self, AMBER, BLUE, GREEN, ORANGE, PINK, SKY, VIOLET};
use crate::light::Signal;
use crate::NAME;

/// How much a key moves the volume and the light, as lite-quick does.
const STEP: i32 = 5;

fn step(percent: u32, up: bool) -> u32 {
    let p = percent as i32;
    let to = if up { (p / STEP + 1) * STEP } else { (p + STEP - 1) / STEP * STEP - STEP };
    if up { to.min(p.max(100)) as u32 } else { to.max(0) as u32 }
}

/// Does what a key says ("volume up", "brightness down") and says it in light; `None` for
/// what lite-quick shows better.
pub fn key(what: &str) -> Option<Signal> {
    let (verb, how) = what.split_once(' ')?;
    match (verb, how) {
        ("volume", "up" | "down" | "mute") => {
            let m = Mixer::open();
            let st = m.status();
            let mut n = st.current(Target::Sink)?.clone();
            if how == "mute" || n.muted && how == "up" {
                m.set_mute(Target::Sink, &n, !n.muted).ok()?;
                n.muted = !n.muted;
            }
            if how != "mute" {
                let to = step(n.volume, how == "up");
                m.set_volume(Target::Sink, &n, to).ok()?;
                n.volume = to;
            }
            bus::status_changed();
            let part = if n.muted { 0.0 } else { (n.volume as f32 / 100.0).min(1.0) };
            let name = if n.muted { t("lite.thread.light.muted").to_string() } else { tf("lite.thread.light.volume", &[("n", &n.volume.to_string())]) };
            Some(Signal { scene: Scene::Volume(part), color: BLUE, name, line: n.label, level: Some(part), ..Default::default() })
        }
        ("brightness", "up" | "down") => {
            let b = Backlight::find()?;
            let to = step((b.get() * 100.0).round() as u32, how == "up") as f32 / 100.0;
            b.set(if how == "up" { to.max(b.get() + b.finest()) } else { to.min(b.get() - b.finest()) }.clamp(0.0, 1.0));
            let part = b.get();
            Some(Signal { scene: Scene::Light(part), color: AMBER, name: tf("lite.thread.light.brightness", &[("n", &(part * 100.0).round().to_string())]), level: Some(part), ..Default::default() })
        }
        _ => None,
    }
}

/// What the devices' thread sent: "stick <name>", "headphones <name>".
pub fn device(what: &str) -> Option<Signal> {
    let (kind, name) = what.split_once(' ').unwrap_or((what, ""));
    let (scene, color, title, open) = match kind {
        "stick" => (Scene::Stick, SKY, "lite.thread.light.stick", Open::App { app: "lite-files".into(), message: "show".into() }),
        "headphones" => (Scene::Headphones, VIOLET, "lite.thread.light.headphones", Open::Nothing),
        _ => return None,
    };
    Some(Signal { scene, color, name: t(title).into(), line: name.into(), open, ..Default::default() })
}

/// The light of a program's notification.
pub fn of_app(app: &str) -> (Scene, u32) {
    match app.trim_start_matches("lite-") {
        "store" | "updates" => (Scene::Updates, GREEN),
        "mail" => (Scene::Door, ORANGE),
        "calendar" => (Scene::Dawn, PINK),
        "clock" => (Scene::Cup, AMBER),
        "tasks" => (Scene::Tasks { done: 0, of: 1 }, GREEN),
        "music" => (Scene::Music, VIOLET),
        "files" => (Scene::Copy(None), SKY),
        "photos" | "phone" | "sync" => (Scene::Arriving(None), SKY),
        "notes" | "word" => (Scene::Page, GREEN),
        "videos" | "capture" => (Scene::Film, VIOLET),
        _ => (Scene::Call, BLUE),
    }
}

/// The scenes the assistant can name for an answer, with the color of each.
pub const SCENES: [&str; 18] = ["sun", "rain", "moon", "dawn", "train", "road", "steps", "call", "timer", "tasks", "battery", "music", "mail", "film", "note", "photo", "headphones", "updates"];

pub fn scene(name: &str, number: &str, now: i64) -> (Scene, u32) {
    let part = number.trim_end_matches(['%', ' ']).parse::<f32>().ok().filter(|_| number.contains('%')).map(|n| (n / 100.0).clamp(0.0, 1.0));
    match name {
        "sun" => (Scene::Sun, AMBER),
        "rain" => (Scene::Rain, SKY),
        "moon" => (Scene::Moon(day::moon(now)), BLUE),
        "dawn" => (Scene::Dawn, PINK),
        "train" => (Scene::Train, PINK),
        "road" => (Scene::Road, PINK),
        "steps" => (Scene::Steps, PINK),
        "timer" => (Scene::Cup, AMBER),
        "tasks" => (tasks(number), GREEN),
        "battery" => (Scene::Battery(part.unwrap_or(0.8)), GREEN),
        "music" => (Scene::Music, VIOLET),
        "mail" => (Scene::Door, ORANGE),
        "film" => (Scene::Film, VIOLET),
        "note" => (Scene::Page, GREEN),
        "photo" => (Scene::Arriving(Some(1.0)), SKY),
        "headphones" => (Scene::Headphones, VIOLET),
        "updates" => (Scene::Updates, GREEN),
        _ => (Scene::Call, BLUE),
    }
}

/// "3/8", or how many are left.
fn tasks(number: &str) -> Scene {
    let n = |s: &str| s.trim().parse::<u8>().ok();
    let (done, of) = number.split_once('/').and_then(|(a, b)| Some((n(a)?, n(b)?))).or(n(number).map(|n| (0, n))).unwrap_or((0, 3));
    let of = of.clamp(1, 8);
    Scene::Tasks { done: done.min(of), of }
}

/// Without a word of the assistant's about it: what the question was about.
pub fn guess(text: &str) -> &'static str {
    let said = lite_thread_core::words::split(text);
    let has = |k: &str| t(k).split(',').any(|w| said.iter().any(|s| s == w.trim()));
    [("lite.thread.light.words.train", "train"), ("lite.thread.light.words.call", "call"), ("lite.thread.words.mail", "mail"), ("lite.thread.words.tasks", "tasks"), ("lite.thread.words.calendar", "dawn"), ("lite.thread.words.notes", "note"), ("lite.thread.words.photos", "photo")].into_iter().find(|w| has(w.0)).map_or("call", |w| w.1)
}

/// A new disk of the kernel's news ("add@/devices/…/usb1/…/block/sdb"): its name in /sys.
fn stick(news: &[u8]) -> Option<String> {
    let mut f = news.split(|b| *b == 0).map(|b| std::str::from_utf8(b).unwrap_or(""));
    let path = f.next()?.strip_prefix("add@")?;
    let disk = path.rsplit_once("/block/")?.1;
    (path.contains("/usb") && !disk.contains('/') && f.any(|l| l == "DEVTYPE=disk")).then(|| disk.to_string())
}

/// "SanDisk Ultra, 32 GB".
fn told(disk: &str) -> Option<String> {
    let read = |f: &str| std::fs::read_to_string(format!("/sys/block/{disk}/{f}")).unwrap_or_default().trim().to_string();
    // (An empty card reader is a disk of nothing.)
    let bytes = read("size").parse::<u64>().ok().filter(|n| *n > 0)? * 512;
    let name = [read("device/vendor"), read("device/model")].join(" ");
    let size = format!("{} GB", (bytes as f64 / 1e9).round().max(1.0));
    Some([name.trim(), &size].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", "))
}

fn uevents() -> Option<OwnedFd> {
    // SAFETY: plain socket calls; the descriptor is owned from here on.
    unsafe {
        let fd = libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK, libc::NETLINK_KOBJECT_UEVENT);
        if fd < 0 {
            return None;
        }
        let own = OwnedFd::from_raw_fd(fd);
        let mut a: libc::sockaddr_nl = std::mem::zeroed();
        a.nl_family = libc::AF_NETLINK as _;
        a.nl_groups = 1;
        (libc::bind(fd, (&raw const a).cast(), std::mem::size_of_val(&a) as _) == 0).then_some(own)
    }
}

/// Where Lite's player writes its state at every change (docs/messages.md).
const PLAYER_STATE: &str = "music-player.json";

fn state_dir() -> std::path::PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, Into::into).join("lite")
}

/// Tells the thread what Lite's player plays, if there is one.
pub fn player() {
    if bus::send(lite_sys::media::PLAYER, "ping") {
        tell_player();
    }
}

fn tell_player() {
    if let Ok(s) = std::fs::read_to_string(state_dir().join(PLAYER_STATE)) {
        bus::send(NAME, &format!("player {s}"));
    }
}

/// The folder where the player writes. (Asking the player itself would need it to be there
/// first, and to be asked again each time it starts.)
fn written() -> Option<std::fs::File> {
    let dir = std::ffi::CString::new(state_dir().into_os_string().into_encoded_bytes()).ok()?;
    // SAFETY: plain calls; the descriptor is owned from here on.
    unsafe {
        let fd = libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK);
        if fd < 0 {
            return None;
        }
        let own = OwnedFd::from_raw_fd(fd);
        (libc::inotify_add_watch(fd, dir.as_ptr(), libc::IN_CLOSE_WRITE | libc::IN_MOVED_TO) >= 0).then(|| own.into())
    }
}

/// Whether one of the files that changed is this one.
fn names(mut events: &[u8], name: &str) -> bool {
    // Each: four numbers of four bytes, the last the length of the name after them.
    while let Some(len) = events.get(12..16).map(|b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]]) as usize) {
        let Some(n) = events.get(16..16 + len) else { break };
        if n.split(|b| *b == 0).next() == Some(name.as_bytes()) {
            return true;
        }
        events = &events[16 + len..];
    }
    false
}

/// Follows the devices for as long as the program runs.
pub fn follow() {
    let _ = std::thread::Builder::new().name("signs".into()).spawn(|| {
        crate::nice();
        let mut kernel = uevents().map(std::fs::File::from);
        let mut files = written();
        let worn = || Mixer::open().status().current(Target::Sink).filter(|n| n.headphones).map(|n| n.label.clone());
        let mut on = worn();
        let mut watch = Mixer::open().watch();
        let mut buf = vec![0u8; 8192];
        loop {
            let mut p: Vec<libc::pollfd> = [kernel.as_ref().map(|k| k.as_raw_fd()), watch.as_ref().map(|w| w.as_fd().as_raw_fd()), files.as_ref().map(|f| f.as_raw_fd())].into_iter().map(|f| libc::pollfd { fd: f.unwrap_or(-1), events: libc::POLLIN, revents: 0 }).collect();
            // Without a sound server it looks for one now and then.
            // SAFETY: the array lives through the call.
            unsafe { libc::poll(p.as_mut_ptr(), p.len() as _, if watch.is_some() { -1 } else { 60_000 }) };
            while let Some(n) = kernel.as_mut().and_then(|k| k.read(&mut buf).ok()).filter(|n| *n > 0) {
                if let Some(d) = stick(&buf[..n]) {
                    // Its size is known a moment later.
                    std::thread::sleep(Duration::from_millis(400));
                    if let Some(s) = told(&d) {
                        bus::send(NAME, &format!("sign stick {s}"));
                    }
                }
            }
            let mut plays = false;
            while let Some(n) = files.as_mut().and_then(|f| f.read(&mut buf).ok()).filter(|n| *n > 0) {
                plays |= names(&buf[..n], PLAYER_STATE);
            }
            if plays {
                tell_player();
            }
            match watch.as_mut().map(|w| w.drain()) {
                Some(Some(false)) => {}
                Some(Some(true)) => {
                    // (Many words for one change: all of them, then one look.)
                    std::thread::sleep(Duration::from_millis(250));
                    if watch.as_mut().is_some_and(|w| w.drain().is_none()) {
                        watch = None;
                    }
                    let now = worn();
                    if let Some(s) = now.as_ref().filter(|_| now != on) {
                        bus::send(NAME, &format!("sign headphones {s}"));
                    }
                    on = now;
                }
                Some(None) => {
                    watch = None;
                    std::thread::sleep(Duration::from_secs(5));
                }
                None => {
                    watch = Mixer::open().watch();
                    on = worn();
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_of_the_player_is_known_among_others() {
        let e = |n: &str| {
            let mut v = vec![0u8; 12];
            v.extend(32u32.to_ne_bytes());
            v.extend(n.bytes().chain(std::iter::repeat(0)).take(32));
            v
        };
        let both = [e("voice.json"), e(PLAYER_STATE)].concat();
        assert!(names(&both, PLAYER_STATE) && !names(&both[..48], PLAYER_STATE) && !names(&both[..60], PLAYER_STATE));
    }

    #[test]
    fn a_stick_is_a_whole_disk_on_usb() {
        let n = |p: &str, t: &str| format!("add@{p}\0ACTION=add\0DEVTYPE={t}\0").into_bytes();
        let usb = "/devices/pci0000:00/0000:00:14.0/usb1/1-2/host6/target6:0:0/6:0:0:0/block/sdb";
        assert_eq!(stick(&n(usb, "disk")).as_deref(), Some("sdb"));
        assert_eq!(stick(&n(&format!("{usb}/sdb1"), "partition")), None);
        assert_eq!(stick(&n("/devices/pci0000:00/ata1/host0/block/sda", "disk")), None);
        assert_eq!(stick(b"remove@/x\0"), None);
    }

    #[test]
    fn keys_and_scenes() {
        assert_eq!([step(42, true), step(100, true), step(42, false), step(3, false)], [45, 100, 40, 0]);
        assert_eq!(scene("tasks", "3/20", 0).0, Scene::Tasks { done: 3, of: 8 });
        assert_eq!(scene("battery", "40%", 0).0, Scene::Battery(0.4));
        assert!(SCENES.iter().filter(|s| scene(s, "", 0).0 == Scene::Call).eq([&"call"]));
        assert!(key("mic mute").is_none() && device("bird x").is_none());
    }
}
