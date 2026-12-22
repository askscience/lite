//! The battery as the Battery menu shows it: charge, state, the charger and the
//! time left, from `/sys/class/power_supply`.

use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Battery {
    pub percent: u32,
    pub charging: bool,
    /// Full, or not charging on the charger.
    pub full: bool,
    /// The charger is connected.
    pub plugged: bool,
    /// Seconds until empty (discharging) or full (charging), when known.
    pub seconds: Option<u64>,
}

impl Battery {
    /// The glyph: `hud/battery-charging`, else `hud/battery-0..4` (LiteAura's `batteryLevel`).
    pub fn icon(&self) -> &'static str {
        if self.charging {
            return "hud/battery-charging";
        }
        match self.percent.min(100) {
            0..=10 => "hud/battery-0",
            11..=30 => "hud/battery-1",
            31..=60 => "hud/battery-2",
            61..=85 => "hud/battery-3",
            _ => "hud/battery-4",
        }
    }

    pub fn low(&self) -> bool {
        !self.charging && !self.plugged && self.percent <= 15
    }
}

/// "1:05" for a number of seconds.
pub fn duration_text(secs: u64) -> String {
    format!("{}:{:02}", secs / 3600, secs / 60 % 60)
}

pub fn battery() -> Option<Battery> {
    battery_in(Path::new("/sys/class/power_supply"))
}

pub fn battery_in(dir: &Path) -> Option<Battery> {
    let read = |p: &Path, f: &str| std::fs::read_to_string(p.join(f)).unwrap_or_default().trim().to_string();
    let num = |p: &Path, f: &str| read(p, f).parse::<f64>().ok();
    let supplies: Vec<_> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).collect();
    let plugged = supplies.iter().any(|p| matches!(read(p, "type").as_str(), "Mains" | "USB") && read(p, "online") == "1");
    let p = supplies.iter().find(|p| read(p, "type") == "Battery" && read(p, "scope") != "Device")?;
    let percent = read(p, "capacity").parse().ok()?;
    let status = read(p, "status");
    let charging = status == "Charging";
    let (now, full, rate) = match (num(p, "energy_now"), num(p, "power_now")) {
        (Some(n), Some(r)) => (n, num(p, "energy_full").unwrap_or(0.0), r),
        _ => (num(p, "charge_now").unwrap_or(0.0), num(p, "charge_full").unwrap_or(0.0), num(p, "current_now").unwrap_or(0.0)),
    };
    let seconds = (rate > 0.0)
        .then(|| if charging { (full - now).max(0.0) / rate } else { now / rate })
        .filter(|h| h.is_finite() && *h > 0.0 && *h < 48.0)
        .map(|h| (h * 3600.0) as u64)
        .filter(|_| charging || status == "Discharging");
    Some(Battery { percent, charging, full: status == "Full" || status == "Not charging", plugged: plugged || charging, seconds })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_discharging_pack() {
        let dir = std::env::temp_dir().join(format!("lite-sys-power-{}", std::process::id()));
        let b = dir.join("BAT0");
        let ac = dir.join("AC");
        std::fs::create_dir_all(&b).unwrap();
        std::fs::create_dir_all(&ac).unwrap();
        for (f, v) in [("type", "Battery"), ("capacity", "42"), ("status", "Discharging"), ("energy_now", "21000000"), ("energy_full", "50000000"), ("power_now", "10500000")] {
            std::fs::write(b.join(f), v).unwrap();
        }
        std::fs::write(ac.join("type"), "Mains").unwrap();
        std::fs::write(ac.join("online"), "0").unwrap();
        let bat = battery_in(&dir).unwrap();
        assert_eq!((bat.percent, bat.charging, bat.plugged, bat.seconds), (42, false, false, Some(7200)));
        assert_eq!(bat.icon(), "hud/battery-2");
        assert_eq!(duration_text(7200 + 300), "2:05");
        std::fs::write(b.join("status"), "Charging").unwrap();
        let bat = battery_in(&dir).unwrap();
        assert_eq!((bat.charging, bat.plugged, bat.seconds, bat.icon()), (true, true, Some(9942), "hud/battery-charging"));
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(battery_in(&dir).is_none());
    }
}

/// Whether the machine saves energy now, so optional background work (an
/// update check) waits: the battery is low and not charging, the firmware's
/// platform profile is a low-power one, or power-profiles-daemon (or its
/// UPower successor) runs the `power-saver` profile. Reads two sysfs files and,
/// only when the daemon runs, one D-Bus property.
pub fn saving() -> bool {
    if battery().is_some_and(|b| b.low()) {
        return true;
    }
    let profile = std::fs::read_to_string("/sys/firmware/acpi/platform_profile").unwrap_or_default();
    if matches!(profile.trim(), "low-power" | "quiet" | "cool") {
        return true;
    }
    let Ok(mut bus) = crate::dbus::Bus::system() else { return false };
    bus.timeout = std::time::Duration::from_secs(2);
    for (name, path) in [("net.hadess.PowerProfiles", "/net/hadess/PowerProfiles"), ("org.freedesktop.UPower.PowerProfiles", "/org/freedesktop/UPower/PowerProfiles")] {
        if bus.has_owner(name) {
            return bus.get_prop(name, path, name, "ActiveProfile").ok().is_some_and(|v| v.as_str() == Some("power-saver"));
        }
    }
    false
}
