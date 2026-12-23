//! Power profiles: the machine's choice between speed and battery, through
//! power-profiles-daemon (or tuned's stand-in for it) on the system bus.

use crate::dbus::{Bus, Value};

/// The service's name, path and interface, the new one first.
const SERVICES: [(&str, &str); 2] = [("org.freedesktop.UPower.PowerProfiles", "/org/freedesktop/UPower/PowerProfiles"), ("net.hadess.PowerProfiles", "/net/hadess/PowerProfiles")];

/// The profiles this knows, from the most sparing.
pub const NAMES: [&str; 3] = ["power-saver", "balanced", "performance"];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Profiles {
    /// The ones of [`NAMES`] the machine has.
    pub have: Vec<&'static str>,
    pub active: String,
}

fn known(v: &Value) -> Vec<&'static str> {
    let names: Vec<&str> = v.items().iter().filter_map(|p| p.get("Profile").map(Value::inner).and_then(Value::as_str)).collect();
    NAMES.into_iter().filter(|n| names.contains(n)).collect()
}

/// The machine's profiles; `None` without the service, or when there is nothing to
/// choose. Starting the service can take a second: not for a thread that draws.
pub fn read() -> Option<Profiles> {
    let mut bus = Bus::system().ok()?;
    SERVICES.iter().find_map(|(name, path)| {
        let all = bus.get_all(name, path, name).ok()?;
        let have = known(all.get("Profiles")?.inner());
        let active = all.get("ActiveProfile")?.inner().as_str()?.to_string();
        (have.len() > 1).then_some(Profiles { have, active })
    })
}

pub fn set(profile: &str) -> Result<Option<Profiles>, String> {
    let mut bus = Bus::system().map_err(|e| e.to_string())?;
    let mut last = String::new();
    for (name, path) in SERVICES {
        match bus.set_prop(name, path, name, "ActiveProfile", Value::str(profile)) {
            Ok(()) => return Ok(read()),
            Err(e) => last = e.to_string(),
        }
    }
    Err(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_profiles_in_our_order() {
        let p = |n: &str| Value::dict(vec![("Driver", Value::str("x")), ("Profile", Value::str(n))]);
        let v = Value::Array(p("x").ty(), vec![p("performance"), p("odd"), p("power-saver")]);
        assert_eq!(known(&v), ["power-saver", "performance"]);
    }
}
