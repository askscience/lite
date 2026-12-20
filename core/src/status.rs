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

/// Wi-Fi bars (0..=3) for a link quality (0..1).
pub fn wifi_level(q: f32) -> u32 {
    if q <= 0.0 {
        0
    } else if q < 0.4 {
        1
    } else if q < 0.7 {
        2
    } else {
        3
    }
}
