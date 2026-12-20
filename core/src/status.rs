//! Machine status shown by the bar and the quick panel: battery and Wi-Fi level.

/// Battery level and whether it is charging, when a battery is in use.
///
/// On mains power a pack that says it is discharging is a dead one misreported by
/// the firmware: nothing worth showing.
pub fn battery() -> Option<(u32, bool)> {
    let read = |p: &std::path::Path, f: &str| std::fs::read_to_string(p.join(f)).unwrap_or_default().trim().to_string();
    let supplies: Vec<_> = std::fs::read_dir("/sys/class/power_supply").ok()?.flatten().map(|e| e.path()).collect();
    let on_mains = supplies.iter().any(|p| read(p, "type") == "Mains" && read(p, "online") == "1");
    for p in supplies {
        if read(&p, "type") != "Battery" {
            continue;
        }
        let cap: u32 = read(&p, "capacity").parse().ok()?;
        return match read(&p, "status").as_str() {
            "Discharging" if !on_mains => Some((cap, false)),
            "Charging" => Some((cap, true)),
            _ => None, // full, not charging or a dead pack on AC
        };
    }
    None
}

/// The top bar's Wi-Fi glyph for a link quality (0..1), or `hud/wifi-off` with
/// no link: `hud/wifi-0` to `hud/wifi-4` by GNOME's thresholds, as LiteAura's
/// `signal_level`.
pub fn wifi_icon(quality: Option<f32>) -> &'static str {
    let Some(q) = quality else { return "hud/wifi-off" };
    match (q * 100.0).round() as u32 {
        s if s > 80 => "hud/wifi-4",
        s if s > 55 => "hud/wifi-3",
        s if s > 30 => "hud/wifi-2",
        s if s > 5 => "hud/wifi-1",
        _ => "hud/wifi-0",
    }
}

/// The volume glyph for a level (0..1): `hud/volume-muted`, else `hud/volume-0`
/// (silent) to `hud/volume-3` (loud), as LiteAura's `volume_level`.
pub fn volume_icon(level: f32, muted: bool) -> &'static str {
    if muted {
        return "hud/volume-muted";
    }
    match (level * 100.0).round() as u32 {
        0 => "hud/volume-0",
        p if p < 34 => "hud/volume-1",
        p if p < 67 => "hud/volume-2",
        _ => "hud/volume-3",
    }
}

/// The battery glyph for a charge (percent): `hud/battery-charging` while
/// charging, else `hud/battery-0` to `hud/battery-4`, as LiteAura's `batteryLevel`.
pub fn battery_icon(percent: u32, charging: bool) -> &'static str {
    if charging {
        return "hud/battery-charging";
    }
    match percent.min(100) {
        0..=10 => "hud/battery-0",
        11..=30 => "hud/battery-1",
        31..=60 => "hud/battery-2",
        61..=85 => "hud/battery-3",
        _ => "hud/battery-4",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hud_glyphs_follow_liteaura_buckets() {
        assert_eq!(wifi_icon(None), "hud/wifi-off");
        assert_eq!(wifi_icon(Some(0.0)), "hud/wifi-0");
        assert_eq!(wifi_icon(Some(0.3)), "hud/wifi-1");
        assert_eq!(wifi_icon(Some(0.31)), "hud/wifi-2");
        assert_eq!(wifi_icon(Some(0.81)), "hud/wifi-4");
        assert_eq!(volume_icon(0.5, true), "hud/volume-muted");
        assert_eq!(volume_icon(0.0, false), "hud/volume-0");
        assert_eq!(volume_icon(0.33, false), "hud/volume-1");
        assert_eq!(volume_icon(0.34, false), "hud/volume-2");
        assert_eq!(volume_icon(0.67, false), "hud/volume-3");
        assert_eq!(battery_icon(10, false), "hud/battery-0");
        assert_eq!(battery_icon(30, false), "hud/battery-1");
        assert_eq!(battery_icon(100, false), "hud/battery-4");
        assert_eq!(battery_icon(50, true), "hud/battery-charging");
    }
}
