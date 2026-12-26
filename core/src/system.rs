//! The machine side: backlight, ALSA volume, Wi-Fi link and power actions.
//!
//! Brightness is written straight to sysfs (a udev rule gives the `video` group write
//! access; under systemd-logind the session may also ask logind), the volume goes
//! through `amixer`. Power actions go through systemd-logind when the system runs
//! systemd (polkit allows them to the active local session), otherwise through
//! `doas -n <prefix>/sbin/lite-powerctl` (`/usr/local` or `/usr`), which a doas rule
//! allows without a password (`sudo -n` when there is no doas).

use std::path::PathBuf;
use std::process::Command;

pub struct Backlight {
    path: PathBuf,
    max: u32,
    /// The lowest level: a screen never goes black.
    min: u32,
}

impl Backlight {
    /// The screen's.
    pub fn find() -> Option<Backlight> {
        Backlight::of("backlight", "", 1)
    }

    /// The keyboard's own light.
    pub fn keyboard() -> Option<Backlight> {
        Backlight::of("leds", "kbd_backlight", 0)
    }

    fn of(class: &str, name: &str, min: u32) -> Option<Backlight> {
        // A test in a private session names a folder of its own: the lights of the
        // machine it runs on stay as they are.
        let base = std::env::var_os("LITE_SYS_CLASS").map_or_else(|| PathBuf::from("/sys/class"), PathBuf::from);
        let dir = std::fs::read_dir(base.join(class)).ok()?.flatten().find(|e| {
            let n = e.file_name();
            let n = n.to_string_lossy();
            // The light of a Touch Bar is not the screen's.
            n.contains(name) && !n.starts_with("appletb")
        })?.path();
        let max = std::fs::read_to_string(dir.join("max_brightness")).ok()?.trim().parse().ok()?;
        (max > 0).then_some(Backlight { path: dir, max, min })
    }

    /// The smallest change this light can make: a keyboard's often has three steps.
    pub fn finest(&self) -> f32 {
        1.0 / self.max as f32
    }

    pub fn get(&self) -> f32 {
        let v: u32 = std::fs::read_to_string(self.path.join("brightness"))
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(self.max);
        v as f32 / self.max as f32
    }

    /// Sets the level (0..1). The lowest step stays above zero: a black panel looks off.
    /// Without write access to sysfs (the user is not in `video`), logind sets it for
    /// the session's own seat.
    pub fn set(&self, f: f32) {
        let v = ((f.clamp(0.0, 1.0) * self.max as f32).round() as u32).max(self.min);
        if std::fs::write(self.path.join("brightness"), v.to_string()).is_err() && systemd() {
            let class = if self.min == 0 { "leds" } else { "backlight" };
            let name = self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let _ = Command::new("busctl")
                .args(["call", "org.freedesktop.login1", "/org/freedesktop/login1/session/auto"])
                .args(["org.freedesktop.login1.Session", "SetBrightness", "ssu", class, &name, &v.to_string()])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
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

/// Lite's own lock screen, which returns once the session is locked; swaylock where
/// it is missing or could not lock.
const LOCK: &str = "{ lite-lock || swaylock -f -c 141a2a; }";

pub fn lock() {
    detached(LOCK);
}

/// Sleeps, locked first unless Settings says not to: no lock, no sleep.
pub fn suspend() {
    let sleep = power_command("suspend");
    detached(&if crate::Settings::load().lock_on_suspend { format!("{LOCK} && {{ {sleep}; }}") } else { sleep });
}

/// Whether the system runs systemd (and so systemd-logind), as sd_booted() checks.
fn systemd() -> bool {
    std::path::Path::new("/run/systemd/system").is_dir()
}

/// The root helper of the lite-session package: a hand install (`/usr/local`) or a
/// distribution package (`/usr`). The doas rule names the same path.
fn powerctl() -> &'static str {
    ["/usr/local/sbin/lite-powerctl", "/usr/sbin/lite-powerctl"]
        .into_iter()
        .find(|p| std::path::Path::new(p).exists())
        .unwrap_or("/usr/local/sbin/lite-powerctl")
}

/// The shell command for `poweroff`, `reboot` or `suspend` on this system: the same
/// packages run on systemd distributions and on Alpine (OpenRC).
fn power_command(action: &str) -> String {
    if systemd() {
        format!("systemctl {action}")
    } else {
        let helper = powerctl();
        format!("doas -n {helper} {action} || sudo -n {helper} {action}")
    }
}

/// Whether the kernel can put this machine to sleep.
pub fn can_sleep() -> bool {
    std::fs::read_to_string("/sys/power/state").is_ok_and(|s| s.split_whitespace().any(|w| matches!(w, "mem" | "freeze" | "standby")))
}

pub fn reboot() {
    detached(&power_command("reboot"));
}

pub fn poweroff() {
    detached(&power_command("poweroff"));
}

pub fn logout() {
    detached("swaymsg exit");
}
