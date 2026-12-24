//! Bluetooth through BlueZ on the system bus: the adapter, its devices, power,
//! discovery, pairing, connecting, forgetting. Mirrors LiteAura's
//! `/api/bluetooth/status`. Nothing is opened when the kernel has no adapter
//! (`/sys/class/bluetooth` is empty), so a machine without Bluetooth pays nothing.

use std::time::Duration;

use crate::dbus::{Answer, Bus, Message, Value};

const BLUEZ: &str = "org.bluez";
const ADAPTER: &str = "org.bluez.Adapter1";
const DEVICE: &str = "org.bluez.Device1";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Device {
    /// The object path.
    pub id: String,
    pub name: String,
    pub address: String,
    pub paired: bool,
    pub connected: bool,
    pub blocked: bool,
    /// "headphones", "headset", "audio", "speaker", "mouse", ... from BlueZ's icon.
    pub kind: String,
    pub rssi: Option<i16>,
    pub battery: Option<u8>,
}

impl Device {
    /// The row glyph: audio devices use the headphones, as LiteAura's `deviceIconName`.
    pub fn icon(&self) -> &'static str {
        match self.kind.as_str() {
            "headset" | "headphones" | "audio" | "speaker" => "hud/headphones",
            _ => "hud/bluetooth",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// BlueZ answers.
    pub available: bool,
    /// Why not, when not; empty when BlueZ does not run.
    pub reason: String,
    /// An adapter exists.
    pub present: bool,
    pub powered: bool,
    pub discovering: bool,
    /// The adapter's name (hci0) or alias.
    pub adapter: String,
    pub devices: Vec<Device>,
}

impl Status {
    pub fn connected(&self) -> Option<&Device> {
        self.devices.iter().find(|d| d.connected)
    }

    /// The bar chip's glyph; `None` hides the chip (no adapter).
    pub fn chip_icon(&self) -> Option<&'static str> {
        if !self.available || !self.present {
            return None;
        }
        Some(match self.connected() {
            Some(d) => d.icon(),
            None if self.powered => "hud/bluetooth",
            None => "hud/bluetooth-off",
        })
    }
}

/// What a device being paired asks of the user.
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    /// Does the device show this number too?
    Confirm(String),
    /// Type this on the device (a keyboard), then Enter. No answer is waited for.
    Show(String),
    /// The device's PIN: letters and digits, or digits only.
    Pin,
    Passkey,
    /// Nothing more: the pairing ended.
    Done,
}

/// Answers a device: `None` refuses, and what a PIN is asked for comes back as text
/// (anything for [`Ask::Confirm`]).
pub type Asker = Box<dyn FnMut(Ask) -> Option<String> + Send>;

const AGENT_PATH: &str = "/org/lite/bluetooth_agent";
const AGENTS: &str = "org.bluez.AgentManager1";

/// The agent's side of a call from BlueZ (`org.bluez.Agent1`).
fn answer(m: &Message, ask: &mut Asker) -> Option<Answer> {
    if m.path != AGENT_PATH {
        return None;
    }
    let no = || Err(("org.bluez.Error.Rejected".to_string(), "refused".to_string()));
    let six = |i: usize| m.body.get(i).and_then(Value::as_i64).map_or(String::new(), |n| format!("{n:06}"));
    Some(match m.member.as_str() {
        "RequestConfirmation" => ask(Ask::Confirm(six(1))).map_or_else(no, |_| Ok(vec![])),
        "DisplayPasskey" => {
            // Sent again after each key: only the first shows it.
            if m.body.get(2).and_then(Value::as_i64).unwrap_or(0) == 0 {
                ask(Ask::Show(six(1)));
            }
            Ok(vec![])
        }
        "DisplayPinCode" => {
            ask(Ask::Show(m.body.get(1).and_then(Value::as_str).unwrap_or("").to_string()));
            Ok(vec![])
        }
        "RequestPinCode" => ask(Ask::Pin).filter(|p| (1..=16).contains(&p.len())).map_or_else(no, |p| Ok(vec![Value::str(p)])),
        "RequestPasskey" => ask(Ask::Passkey).and_then(|p| p.parse::<u32>().ok()).filter(|p| *p < 1_000_000).map_or_else(no, |p| Ok(vec![Value::U32(p)])),
        "Cancel" | "Release" => {
            ask(Ask::Done);
            Ok(vec![])
        }
        // The user asked for this pairing, so the device may use its services.
        "RequestAuthorization" | "AuthorizeService" => Ok(vec![]),
        _ => no(),
    })
}

/// Whether the kernel knows an adapter: the cheap check before any D-Bus.
pub fn adapter_present() -> bool {
    std::fs::read_dir("/sys/class/bluetooth").is_ok_and(|mut d| d.next().is_some())
}

pub struct Bluez {
    pub bus: Bus,
}

fn kind_of(icon: &str) -> String {
    // BlueZ icons: audio-headphones, audio-headset, audio-card, input-mouse, phone...
    match icon {
        "audio-headphones" => "headphones",
        "audio-headset" => "headset",
        "audio-card" => "speaker",
        i if i.starts_with("audio") => "audio",
        i => i.strip_prefix("input-").unwrap_or(i),
    }
    .to_string()
}

/// The status from a `GetManagedObjects` answer.
pub fn parse(objects: &Value) -> Status {
    let mut s = Status { available: true, ..Default::default() };
    let mut adapter_path = None;
    for (path, ifaces) in objects.entries() {
        if let Some(a) = ifaces.get(ADAPTER) {
            if adapter_path.is_none() {
                adapter_path = Some(path.to_string());
                s.present = true;
                s.powered = a.get("Powered").and_then(Value::as_bool).unwrap_or(false);
                s.discovering = a.get("Discovering").and_then(Value::as_bool).unwrap_or(false);
                s.adapter = path.rsplit('/').next().unwrap_or("").to_string();
            }
        }
    }
    for (path, ifaces) in objects.entries() {
        let Some(d) = ifaces.get(DEVICE) else { continue };
        if adapter_path.as_deref().is_some_and(|a| !path.starts_with(a)) {
            continue;
        }
        let str_of = |k: &str| d.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let flag = |k: &str| d.get(k).and_then(Value::as_bool).unwrap_or(false);
        let address = str_of("Address");
        let name = d.get("Alias").or_else(|| d.get("Name")).and_then(Value::as_str).unwrap_or(&address).to_string();
        s.devices.push(Device {
            id: path.to_string(),
            name,
            address,
            paired: flag("Paired"),
            connected: flag("Connected"),
            blocked: flag("Blocked"),
            kind: kind_of(&str_of("Icon")),
            rssi: d.get("RSSI").and_then(Value::as_i64).map(|v| v as i16),
            battery: ifaces.get("org.bluez.Battery1").and_then(|b| b.get("Percentage")).and_then(Value::as_i64).map(|v| v.clamp(0, 100) as u8),
        });
    }
    // Connected first, then paired, then the closest.
    s.devices.sort_by(|a, b| {
        b.connected.cmp(&a.connected).then(b.paired.cmp(&a.paired)).then(b.rssi.unwrap_or(-200).cmp(&a.rssi.unwrap_or(-200))).then(a.name.cmp(&b.name))
    });
    s
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

impl Bluez {
    /// Connects when the kernel has an adapter and BlueZ runs; subscribes to its signals.
    pub fn open() -> Result<Bluez, Status> {
        if !adapter_present() {
            return Err(Status { available: true, ..Default::default() });
        }
        let mut bus = Bus::system().map_err(|e| Status { reason: e.to_string(), ..Default::default() })?;
        if !bus.has_owner(BLUEZ) {
            return Err(Status::default());
        }
        let _ = bus.add_match(&format!("type='signal',sender='{BLUEZ}'"));
        Ok(Bluez { bus })
    }

    pub fn status(&mut self) -> Status {
        match self.bus.managed_objects(BLUEZ, "/") {
            Ok(o) => parse(&o),
            Err(e) => Status { reason: e.to_string(), ..Default::default() },
        }
    }

    fn adapter(&mut self) -> Result<String, String> {
        let s = self.bus.managed_objects(BLUEZ, "/").map_err(err)?;
        let found = s.entries().find(|(_, i)| i.get(ADAPTER).is_some()).map(|(p, _)| p.to_string());
        found.ok_or_else(|| "no Bluetooth adapter".into())
    }

    pub fn set_powered(&mut self, on: bool) -> Result<(), String> {
        if on && crate::rfkill::state(crate::rfkill::Radio::Bluetooth).soft {
            crate::rfkill::set_blocked(crate::rfkill::Radio::Bluetooth, false)?;
            std::thread::sleep(Duration::from_millis(300));
        }
        let a = self.adapter()?;
        self.bus.set_prop(BLUEZ, &a, ADAPTER, "Powered", Value::Bool(on)).map_err(err)
    }

    /// Searches for a while (`StartDiscovery`; BlueZ stops when this connection closes).
    pub fn start_discovery(&mut self) -> Result<(), String> {
        let a = self.adapter()?;
        self.bus.call(BLUEZ, &a, ADAPTER, "StartDiscovery", vec![]).map(|_| ()).map_err(err)
    }

    pub fn stop_discovery(&mut self) {
        if let Ok(a) = self.adapter() {
            let _ = self.bus.call(BLUEZ, &a, ADAPTER, "StopDiscovery", vec![]);
        }
    }

    fn device_call(&mut self, id: &str, member: &str) -> Result<(), String> {
        let old = self.bus.timeout;
        self.bus.timeout = Duration::from_secs(if member == "Pair" { 120 } else { 45 });
        let r = self.bus.call(BLUEZ, id, DEVICE, member, vec![]);
        self.bus.timeout = old;
        r.map(|_| ()).map_err(err)
    }

    /// Pairs, trusts and connects a new device; `ask` answers what it wants to know
    /// (a number to compare, a PIN), and may take its time.
    pub fn pair(&mut self, id: &str, mut ask: Asker) -> Result<(), String> {
        self.bus.set_handler(Box::new(move |m| answer(m, &mut ask)));
        // BlueZ asks this connection only about what this connection pairs.
        let args = vec![Value::path(AGENT_PATH), Value::str("KeyboardDisplay")];
        let agent = self.bus.call(BLUEZ, "/org/bluez", AGENTS, "RegisterAgent", args).is_ok();
        let r = self.device_call(id, "Pair");
        if agent {
            // `Release` or not, the dialog goes.
            let _ = self.bus.call(BLUEZ, "/org/bluez", AGENTS, "UnregisterAgent", vec![Value::path(AGENT_PATH)]);
        }
        r?;
        let _ = self.bus.set_prop(BLUEZ, id, DEVICE, "Trusted", Value::Bool(true));
        self.device_call(id, "Connect")
    }

    pub fn connect(&mut self, id: &str) -> Result<(), String> {
        self.device_call(id, "Connect")
    }

    pub fn disconnect(&mut self, id: &str) -> Result<(), String> {
        self.device_call(id, "Disconnect")
    }

    pub fn forget(&mut self, id: &str) -> Result<(), String> {
        let a = self.adapter()?;
        self.bus.call(BLUEZ, &a, ADAPTER, "RemoveDevice", vec![Value::path(id)]).map(|_| ()).map_err(err)
    }

    /// Sleeps until BlueZ reports a change or `wait` passes.
    pub fn wait_change(&mut self, wait: Duration) -> bool {
        self.bus.wait_signals(wait).is_ok_and(|v| !v.is_empty())
    }

    /// The signals that came in, without waiting; Err when the bus went away.
    pub fn changed(&mut self) -> std::io::Result<bool> {
        self.bus.signals().map(|v| !v.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dbus::Ty;

    fn entry(k: &str, v: Value) -> Value {
        Value::Entry(Box::new(Value::str(k)), Box::new(v))
    }

    fn obj(path: &str, ifaces: Vec<(&str, Value)>) -> Value {
        let inner = Ty::Array(Box::new(Ty::Entry(Box::new(Ty::Str), Box::new(Ty::Var))));
        Value::Entry(
            Box::new(Value::path(path)),
            Box::new(Value::Array(Ty::Entry(Box::new(Ty::Str), Box::new(inner)), ifaces.into_iter().map(|(k, v)| entry(k, v)).collect())),
        )
    }

    #[test]
    fn the_agent_answers_a_device() {
        use std::sync::{Arc, Mutex};
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        let mut ask: Asker = Box::new(move |a| {
            s.lock().unwrap().push(a.clone());
            match a {
                Ask::Confirm(n) => (n == "001234").then(String::new),
                Ask::Pin | Ask::Passkey => Some("0042".into()),
                _ => None,
            }
        });
        let dev = || Value::path("/org/bluez/hci0/dev_AA");
        let mut call = |member: &str, mut body: Vec<Value>| {
            body.insert(0, dev());
            answer(&Message::call("", AGENT_PATH, "org.bluez.Agent1", member, body), &mut ask).unwrap()
        };
        assert_eq!(call("RequestConfirmation", vec![Value::U32(1234)]), Ok(vec![]));
        assert!(call("RequestConfirmation", vec![Value::U32(9)]).is_err());
        assert_eq!(call("RequestPinCode", vec![]), Ok(vec![Value::str("0042")]));
        assert_eq!(call("RequestPasskey", vec![]), Ok(vec![Value::U32(42)]));
        assert_eq!(call("DisplayPasskey", vec![Value::U32(7), Value::U16(0)]), Ok(vec![]));
        assert_eq!(call("DisplayPasskey", vec![Value::U32(7), Value::U16(1)]), Ok(vec![]));
        assert_eq!(seen.lock().unwrap().iter().filter(|a| matches!(a, Ask::Show(_))).count(), 1);
        assert!(call("Nonsense", vec![]).is_err());
        let other = Message::call("", "/elsewhere", "org.bluez.Agent1", "Release", vec![]);
        assert!(answer(&other, &mut ask).is_none());
    }

    #[test]
    fn status_from_objects() {
        let objects = Value::Array(
            Ty::Entry(Box::new(Ty::Path), Box::new(Ty::Var)),
            vec![
                obj("/org/bluez/hci0", vec![(ADAPTER, Value::dict(vec![("Powered", Value::Bool(true)), ("Discovering", Value::Bool(false))]))]),
                obj(
                    "/org/bluez/hci0/dev_AA",
                    vec![
                        (DEVICE, Value::dict(vec![("Address", Value::str("AA")), ("Alias", Value::str("Buds")), ("Paired", Value::Bool(true)), ("Connected", Value::Bool(true)), ("Icon", Value::str("audio-headphones"))])),
                        ("org.bluez.Battery1", Value::dict(vec![("Percentage", Value::Byte(80))])),
                    ],
                ),
                obj("/org/bluez/hci0/dev_BB", vec![(DEVICE, Value::dict(vec![("Address", Value::str("BB")), ("RSSI", Value::I16(-60)), ("Icon", Value::str("input-mouse"))]))]),
            ],
        );
        let s = parse(&objects);
        assert!(s.present && s.powered && !s.discovering);
        assert_eq!(s.adapter, "hci0");
        assert_eq!(s.devices.len(), 2);
        let buds = &s.devices[0];
        assert_eq!((buds.name.as_str(), buds.battery, buds.kind.as_str(), buds.icon()), ("Buds", Some(80), "headphones", "hud/headphones"));
        assert_eq!(s.chip_icon(), Some("hud/headphones"));
        assert_eq!((s.devices[1].name.as_str(), s.devices[1].rssi, s.devices[1].kind.as_str()), ("BB", Some(-60), "mouse"));
        let off = Status { available: true, present: true, ..Default::default() };
        assert_eq!(off.chip_icon(), Some("hud/bluetooth-off"));
        assert_eq!(Status::default().chip_icon(), None);
    }
}
