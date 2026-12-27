//! What the Overview and the devices say of the machine, read off the window's thread:
//! the network managers, the sound server and the hardware may take a while to answer.
//! Nothing is read while no page asks.

use std::collections::HashSet;
use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use lite_core::wallpaper;
use lite_sys::mixer::{self, Mixer};
use lite_sys::{bt, wifi};
use lite_ui::tiny_skia::Pixmap;

pub enum Ask {
    Net,
    Sound,
    Hardware,
    /// Wallpapers to show small.
    Paper(usize),
    Wifi(bool),
    Bluetooth(bool),
    /// The output with this id is the one in use.
    Output(String),
    /// The volume in percent, and the silence, of the output in use.
    Volume(u32),
    Mute(bool),
}

enum Got {
    Wifi(Box<wifi::Status>),
    Bluetooth(bt::Status),
    Sound(mixer::Status),
    Hardware(String),
    Paper(usize, Pixmap),
}

/// The size a wallpaper is kept in for the tiles.
const PAPER: (u32, u32) = (480, 270);
/// How long after a switch the managers are asked again: joining a network takes a while.
const SETTLE: Duration = Duration::from_secs(4);

#[derive(Default)]
pub struct Machine {
    worker: Option<(Sender<Ask>, Receiver<Got>, UnixStream)>,
    pub wifi: Option<Box<wifi::Status>>,
    pub bt: Option<bt::Status>,
    pub sound: Option<mixer::Status>,
    /// `Debian 13 · 16 GB · Intel Iris`.
    pub hardware: String,
    pub papers: Vec<(usize, Pixmap)>,
    asked: HashSet<usize>,
}

impl Machine {
    pub fn ask(&mut self, a: Ask) {
        if self.worker.is_none() {
            self.worker = spawn();
        }
        if let Some((tx, ..)) = &self.worker {
            let _ = tx.send(a);
        }
    }

    /// Wallpaper `k`, asked for the first time it is wanted.
    pub fn paper(&mut self, k: usize) -> Option<&Pixmap> {
        if self.asked.insert(k) {
            self.ask(Ask::Paper(k));
        }
        self.papers.iter().find(|p| p.0 == k).map(|p| &p.1)
    }

    /// The output in use is at `volume` now: what was read before is old.
    pub fn heard(&mut self, volume: u32, muted: bool) {
        let Some(s) = self.sound.as_mut() else { return };
        let id = s.current(mixer::Target::Sink).map(|n| n.id.clone());
        if let Some(n) = s.sinks.iter_mut().find(|n| Some(&n.id) == id.as_ref()) {
            (n.volume, n.muted) = (volume, muted);
        }
    }

    pub fn fd(&self) -> Option<BorrowedFd<'_>> {
        self.worker.as_ref().map(|w| w.2.as_fd())
    }

    /// Takes what was read; true when there is something new.
    pub fn take(&mut self) -> bool {
        let Some((_, rx, wake)) = &self.worker else { return false };
        let mut buf = [0u8; 64];
        while matches!((&mut &*wake).read(&mut buf), Ok(n) if n > 0) {}
        let mut any = false;
        while let Ok(g) = rx.try_recv() {
            any = true;
            match g {
                Got::Wifi(s) => self.wifi = Some(s),
                Got::Bluetooth(s) => self.bt = Some(s),
                Got::Sound(s) => self.sound = Some(s),
                Got::Hardware(s) => self.hardware = s,
                Got::Paper(k, p) => self.papers.push((k, p)),
            }
        }
        any
    }
}

fn spawn() -> Option<(Sender<Ask>, Receiver<Got>, UnixStream)> {
    let (wake, tell) = UnixStream::pair().ok()?;
    wake.set_nonblocking(true).ok()?;
    let (tx, asks) = channel::<Ask>();
    let (reply, rx) = channel::<Got>();
    std::thread::Builder::new()
        .name("machine".into())
        .spawn(move || {
            let send = |g: Got| {
                let _ = reply.send(g);
                let _ = (&tell).write(&[1]);
            };
            let net = || {
                send(Got::Wifi(match wifi::open() {
                    Ok(mut m) => Box::new(m.status()),
                    Err(s) => s,
                }));
                if bt::adapter_present() {
                    send(Got::Bluetooth(match bt::Bluez::open() {
                        Ok(mut b) => b.status(),
                        Err(s) => s,
                    }));
                }
            };
            let sound = || send(Got::Sound(Mixer::open().status()));
            // On the output in use, through the sound server when there is one.
            let current = |f: &dyn Fn(&Mixer, &mixer::Node) -> Result<(), String>| {
                let m = Mixer::open();
                if let Some(Err(e)) = m.status().current(mixer::Target::Sink).map(|n| f(&m, n)) {
                    eprintln!("lite-settings: sound: {e}");
                }
                lite_core::bus::status_changed();
            };
            let mut again: Option<Instant> = None;
            let mut next: Option<Ask> = None;
            loop {
                let ask = match (next.take(), again) {
                    (Some(a), _) => Ok(a),
                    (None, again) => match again {
                        Some(t) => asks.recv_timeout(t.saturating_duration_since(Instant::now())),
                        None => asks.recv().map_err(|_| RecvTimeoutError::Disconnected),
                    },
                };
                match ask {
                    Ok(Ask::Net) => net(),
                    Ok(Ask::Sound) => sound(),
                    Ok(Ask::Hardware) => send(Got::Hardware(hardware())),
                    Ok(Ask::Paper(k)) => {
                        if let Some(mut p) = Pixmap::new(PAPER.0, PAPER.1) {
                            wallpaper::paint(&mut p, k, false);
                            send(Got::Paper(k, p));
                        }
                    }
                    Ok(Ask::Wifi(on)) => {
                        if let Err(e) = wifi::open().map_err(|s| s.reason).and_then(|mut m| m.set_enabled(on)) {
                            eprintln!("lite-settings: Wi-Fi: {e}");
                        }
                        net();
                        again = Some(Instant::now() + SETTLE);
                    }
                    Ok(Ask::Bluetooth(on)) => {
                        if let Err(e) = bt::Bluez::open().map_err(|s| s.reason).and_then(|mut b| b.set_powered(on)) {
                            eprintln!("lite-settings: Bluetooth: {e}");
                        }
                        net();
                        again = Some(Instant::now() + SETTLE);
                    }
                    Ok(Ask::Output(id)) => {
                        let m = Mixer::open();
                        if let Some(n) = m.status().sinks.iter().find(|n| n.id == id) {
                            if let Err(e) = m.set_default(mixer::Target::Sink, n) {
                                eprintln!("lite-settings: {id}: {e}");
                            }
                        }
                        lite_core::bus::status_changed();
                        sound();
                    }
                    Ok(Ask::Volume(mut v)) => {
                        // A drag asks faster than the server answers: the last one counts.
                        while let Ok(a) = asks.try_recv() {
                            match a {
                                Ask::Volume(newer) => v = newer,
                                other => {
                                    next = Some(other);
                                    break;
                                }
                            }
                        }
                        current(&|m, n| m.set_volume(mixer::Target::Sink, n, v).and_then(|_| if n.muted { m.set_mute(mixer::Target::Sink, n, false) } else { Ok(()) }));
                    }
                    Ok(Ask::Mute(on)) => {
                        current(&|m, n| m.set_mute(mixer::Target::Sink, n, on));
                        sound();
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        again = None;
                        net();
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        })
        .ok()?;
    Some((tx, rx, wake))
}

/// The system, the memory and the graphics card in one line.
fn hardware() -> String {
    let m = lite_hw::machine();
    let os = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let of = |key: &str| os.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=')).map(|v| v.trim_matches('"').to_string()).unwrap_or_default();
    // A card without a name in the list has its number: the maker says more.
    let card = m.gpus.first().map_or("", |g| if g.model.is_empty() || g.model.contains("0x") { g.vendor.name() } else { &g.model });
    line(&of("NAME"), &of("VERSION_ID"), m.ram, card)
}

fn line(name: &str, version: &str, ram: u64, card: &str) -> String {
    // `Debian GNU/Linux 13`, `Fedora Linux 45`: the word everybody knows.
    let name = name.split_whitespace().next().unwrap_or("Linux");
    let version = version.split('.').take(2).collect::<Vec<_>>().join(".");
    let gb = match (ram as f64 / (1u64 << 30) as f64).ceil() as u64 {
        // The firmware keeps some for itself.
        n if n > 8 => format!("{} GB", n.div_ceil(4) * 4),
        n => format!("{n} GB"),
    };
    [format!("{name} {version}").trim().to_string(), gb, card.to_string()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")
}

/// How many updates the last check found (`lite-store --check-updates` keeps their names).
pub fn updates() -> usize {
    let cache = std::env::var_os("XDG_CACHE_HOME").map(std::path::PathBuf::from).unwrap_or_else(|| std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cache"));
    std::fs::read_to_string(cache.join("lite/store/announced-updates")).map_or(0, |t| t.lines().filter(|l| !l.is_empty()).count())
}

/// The computer's own name.
pub fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname").map(|s| s.trim().to_string()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::line;

    #[test]
    fn the_machine_in_one_line() {
        assert_eq!(line("Debian GNU/Linux", "13", 16_600_000_000, "Intel Iris"), "Debian 13 · 16 GB · Intel Iris");
        assert_eq!(line("Alpine Linux", "3.25.1", 1_900_000_000, ""), "Alpine 3.25 · 2 GB");
    }
}
