//! The machine side: backlight, ALSA volume, Wi-Fi link and power actions.
//!
//! Brightness is written straight to sysfs (a udev rule gives the `video` group write
//! access), the volume goes through `amixer`, power actions through
//! `doas -n <prefix>/sbin/lite-powerctl` (`/usr/local` or `/usr`), which doas allows
//! without a password.

use std::path::PathBuf;
use std::process::Command;

pub struct Backlight {
    path: PathBuf,
    max: u32,
}

impl Backlight {
    pub fn find() -> Option<Backlight> {
        let dir = std::fs::read_dir("/sys/class/backlight").ok()?.flatten().next()?.path();
        let max = std::fs::read_to_string(dir.join("max_brightness")).ok()?.trim().parse().ok()?;
        (max > 0).then_some(Backlight { path: dir, max })
    }

    pub fn get(&self) -> f32 {
        let v: u32 = std::fs::read_to_string(self.path.join("brightness"))
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(self.max);
        v as f32 / self.max as f32
    }

    /// Sets the level (0..1). The lowest step stays above zero: a black panel looks off.
    pub fn set(&self, f: f32) {
        let v = ((f.clamp(0.0, 1.0) * self.max as f32).round() as u32).max(1);
        let _ = std::fs::write(self.path.join("brightness"), v.to_string());
    }
}

/// Master volume (0..1) and whether it is muted.
pub fn volume() -> Option<(f32, bool)> {
    let out = Command::new("amixer").args(["get", "Master"]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().rev().find(|l| l.contains('%'))?;
    let pct: f32 = line.split('[').nth(1)?.split('%').next()?.parse().ok()?;
    let muted = line.contains("[off]");
    Some((pct / 100.0, muted))
}

pub fn set_volume(f: f32) {
    let pct = (f.clamp(0.0, 1.0) * 100.0).round() as u32;
    let _ = Command::new("amixer").args(["-q", "sset", "Master", &format!("{pct}%"), "unmute"]).status();
}

pub fn toggle_mute() {
    let _ = Command::new("amixer").args(["-q", "sset", "Master", "toggle"]).status();
}

/// Link quality of the first wireless interface (0..1), from /proc: no process to start.
pub fn wifi_quality() -> Option<(String, f32)> {
    let text = std::fs::read_to_string("/proc/net/wireless").ok()?;
    let line = text.lines().nth(2)?;
    let mut parts = line.split_whitespace();
    let iface = parts.next()?.trim_end_matches(':').to_string();
    let _status = parts.next()?;
    let q: f32 = parts.next()?.trim_end_matches('.').parse().ok()?;
    Some((iface, (q / 70.0).clamp(0.0, 1.0)))
}

/// Network name of the interface's current link.
pub fn wifi_ssid(iface: &str) -> Option<String> {
    let out = Command::new("iw").args(["dev", iface, "link"]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines().find_map(|l| l.trim().strip_prefix("SSID: ").map(str::to_string))
}

fn detached(cmd: &str) {
    let _ = Command::new("sh").arg("-c").arg(format!("({cmd}) >/dev/null 2>&1 &")).status();
}

const LOCK: &str = "swaylock -f -c 141a2a";

pub fn lock() {
    detached(LOCK);
}

pub fn suspend() {
    detached(&format!("{LOCK} && doas -n {} suspend", powerctl()));
}

/// The root helper of the lite-session package: a hand install (`/usr/local`) or a
/// distribution package (`/usr`). The doas rule names the same path.
fn powerctl() -> &'static str {
    ["/usr/local/sbin/lite-powerctl", "/usr/sbin/lite-powerctl"]
        .into_iter()
        .find(|p| std::path::Path::new(p).exists())
        .unwrap_or("/usr/local/sbin/lite-powerctl")
}

pub fn reboot() {
    detached(&format!("doas -n {} reboot", powerctl()));
}

pub fn poweroff() {
    detached(&format!("doas -n {} poweroff", powerctl()));
}

pub fn logout() {
    detached("swaymsg exit");
}
