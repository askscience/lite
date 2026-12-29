//! Network links as the kernel sees them, whatever manages them: interfaces,
//! carrier, Wi-Fi signal, the default route, and a netlink socket that wakes a
//! poll loop when a link or an address changes. This is all the top bar needs
//! for its network chip; the menu asks the manager ([`crate::wifi`]).

use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::path::Path;

/// One network interface.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Iface {
    pub name: String,
    pub wireless: bool,
    /// `operstate` is `up`.
    pub up: bool,
    /// Megabits per second, for a wired link that reports it.
    pub speed: Option<u32>,
}

/// The physical interfaces (no loopback, bridges, tunnels or virtual ones).
pub fn interfaces() -> Vec<Iface> {
    interfaces_in(Path::new("/sys/class/net"))
}

pub fn interfaces_in(dir: &Path) -> Vec<Iface> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else { return out };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        // Only real hardware has a `device` link; type 1 is Ethernet (and Wi-Fi).
        if !p.join("device").exists() || read(&p, "type") != "1" {
            continue;
        }
        let wireless = p.join("wireless").exists() || p.join("phy80211").exists();
        let up = read(&p, "operstate") == "up";
        let speed = (!wireless && up).then(|| read(&p, "speed").parse::<i64>().ok()).flatten().filter(|s| *s > 0).map(|s| s as u32);
        out.push(Iface { name, wireless, up, speed });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn read(p: &Path, f: &str) -> String {
    std::fs::read_to_string(p.join(f)).unwrap_or_default().trim().to_string()
}

/// Signal quality (0..1) of a wireless interface, from `/proc/net/wireless`.
pub fn wifi_quality(iface: &str) -> Option<f32> {
    parse_wireless(&std::fs::read_to_string("/proc/net/wireless").ok()?, iface)
}

pub fn parse_wireless(text: &str, iface: &str) -> Option<f32> {
    text.lines().skip(2).find_map(|l| {
        let mut parts = l.split_whitespace();
        let name = parts.next()?.trim_end_matches(':');
        if name != iface {
            return None;
        }
        let _status = parts.next()?;
        let q: f32 = parts.next()?.trim_end_matches('.').parse().ok()?;
        Some((q / 70.0).clamp(0.0, 1.0))
    })
}

/// A signal in dBm as a percentage, as NetworkManager reports it.
pub fn dbm_percent(dbm: i32) -> u8 {
    ((dbm + 100) * 2).clamp(0, 100) as u8
}

/// The level glyph bucket (0..4) of a signal percentage, GNOME's thresholds
/// as LiteAura's `signal_level`.
pub fn signal_level(percent: u8) -> u8 {
    match percent {
        s if s > 80 => 4,
        s if s > 55 => 3,
        s if s > 30 => 2,
        s if s > 5 => 1,
        _ => 0,
    }
}

/// Whether the machine has a default route (IPv4 or IPv6): the cheap "online".
pub fn online() -> bool {
    let v4 = std::fs::read_to_string("/proc/net/route")
        .map(|t| t.lines().skip(1).any(|l| l.split_whitespace().nth(1) == Some("00000000")))
        .unwrap_or(false);
    v4 || std::fs::read_to_string("/proc/net/ipv6_route")
        .map(|t| t.lines().any(|l| l.starts_with("00000000000000000000000000000000 00") && !l.trim_end().ends_with(" lo")))
        .unwrap_or(false)
}

/// What the top bar's network chip shows, read from the kernel alone.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Chip {
    /// A wireless interface exists.
    pub wifi_present: bool,
    pub wifi_blocked_soft: bool,
    pub wifi_blocked_hard: bool,
    /// The wireless link is up, with its signal (0..100).
    pub wifi: Option<u8>,
    /// A wired link is up.
    pub ethernet: bool,
}

impl Chip {
    pub fn read() -> Chip {
        let ifaces = interfaces();
        let rf = crate::rfkill::state(crate::rfkill::Radio::Wlan);
        let wifi = ifaces
            .iter()
            .find(|i| i.wireless && i.up)
            .map(|i| wifi_quality(&i.name).map(|q| (q * 100.0).round() as u8).unwrap_or(0));
        Chip {
            wifi_present: ifaces.iter().any(|i| i.wireless) || rf.present,
            wifi_blocked_soft: rf.soft,
            wifi_blocked_hard: rf.hard,
            wifi,
            ethernet: ifaces.iter().any(|i| !i.wireless && i.up),
        }
    }

    /// The chip's glyph, as LiteAura's network chip picks it; `None` hides it.
    pub fn icon(&self) -> Option<&'static str> {
        const WIFI: [&str; 5] = ["hud/wifi-0", "hud/wifi-1", "hud/wifi-2", "hud/wifi-3", "hud/wifi-4"];
        Some(match (self.wifi, self.ethernet) {
            (Some(s), _) => WIFI[signal_level(s) as usize],
            (None, true) => "hud/ethernet",
            _ if !self.wifi_present => return None,
            _ if self.wifi_blocked_hard => "hud/wifi-blocked",
            _ if self.wifi_blocked_soft => "hud/wifi-off",
            _ => "hud/wifi-0",
        })
    }

    /// Shown dimmed: nothing connected.
    pub fn dim(&self) -> bool {
        self.wifi.is_none() && !self.ethernet
    }
}

/// A route netlink socket subscribed to link and address changes.
pub struct Watch {
    fd: OwnedFd,
}

/// Links, IPv4 and IPv6 addresses, IPv4 routes: RTMGRP_LINK, _IPV4_IFADDR, _IPV6_IFADDR and
/// _IPV4_ROUTE of rtnetlink.h, which libc does not name on Android.
const GROUPS: u32 = 0x1 | 0x10 | 0x100 | 0x40;

impl Watch {
    pub fn open() -> io::Result<Watch> {
        // SAFETY: plain socket calls; the fd is owned right after.
        unsafe {
            let raw = libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC, libc::NETLINK_ROUTE);
            if raw < 0 {
                return Err(io::Error::last_os_error());
            }
            let fd = OwnedFd::from_raw_fd(raw);
            let mut addr: libc::sockaddr_nl = std::mem::zeroed();
            addr.nl_family = libc::AF_NETLINK as u16;
            addr.nl_groups = GROUPS;
            let r = libc::bind(fd.as_raw_fd(), &addr as *const _ as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t);
            if r < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Watch { fd })
        }
    }

    /// Reads the waiting messages; true when there was at least one.
    pub fn drain(&mut self) -> bool {
        let mut buf = [0u8; 8192];
        let mut any = false;
        loop {
            // SAFETY: reading into a local buffer.
            let n = unsafe { libc::recv(self.fd.as_raw_fd(), buf.as_mut_ptr() as *mut _, buf.len(), 0) };
            if n <= 0 {
                break;
            }
            any = true;
        }
        any
    }
}

impl AsFd for Watch {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wireless_table() {
        let t = "Inter-| sta-|   Quality        |   Discarded packets\n face | tus | link level noise |  nwid  crypt\n wlan0: 0000   49.  -61.  -256        0      0\n";
        assert_eq!(parse_wireless(t, "wlan0"), Some(0.7));
        assert_eq!(parse_wireless(t, "wlan1"), None);
    }

    #[test]
    fn signal_buckets_and_dbm() {
        assert_eq!(dbm_percent(-50), 100);
        assert_eq!(dbm_percent(-75), 50);
        assert_eq!(dbm_percent(-110), 0);
        assert_eq!(signal_level(81), 4);
        assert_eq!(signal_level(80), 3);
        assert_eq!(signal_level(31), 2);
        assert_eq!(signal_level(5), 0);
    }

    #[test]
    fn chip_glyphs() {
        let mut c = Chip { wifi_present: true, ..Default::default() };
        assert_eq!(c.icon(), Some("hud/wifi-0"));
        assert!(c.dim());
        c.wifi_blocked_soft = true;
        assert_eq!(c.icon(), Some("hud/wifi-off"));
        c.wifi_blocked_hard = true;
        assert_eq!(c.icon(), Some("hud/wifi-blocked"));
        c.ethernet = true;
        assert_eq!(c.icon(), Some("hud/ethernet"));
        c.wifi = Some(90);
        assert_eq!(c.icon(), Some("hud/wifi-4"));
        assert!(!c.dim());
        assert_eq!(Chip::default().icon(), None);
    }

    #[test]
    fn netlink_socket_opens() {
        // Read-only: subscribing changes nothing.
        let mut w = Watch::open().unwrap();
        let _ = w.drain();
    }
}
