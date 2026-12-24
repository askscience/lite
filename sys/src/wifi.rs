//! Wi-Fi networks: the state, the visible networks, joining and leaving, through
//! whatever manages Wi-Fi on this machine, found at run time:
//!
//! 1. NetworkManager on the system bus;
//! 2. else iwd on the system bus (a passphrase goes through an agent object);
//! 3. else wpa_supplicant's control socket (`/run/wpa_supplicant/<iface>`; the
//!    user needs its `ctrl_interface_group`, and `update_config=1` keeps joined
//!    networks).
//!
//! The radio switch is NetworkManager's `WirelessEnabled`, iwd's device
//! `Powered`, or rfkill under wpa_supplicant. Every call blocks: the menu runs
//! them on a worker thread ([`Manager::wait_change`] sleeps until something changes).
//! The status mirrors LiteAura's `/api/network/status`.

use std::os::unix::net::UnixDatagram;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::dbus::{Bus, Ty, Value};
use crate::link;

/// A visible network.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Network {
    pub ssid: String,
    /// Signal, 0..100.
    pub strength: u8,
    pub secured: bool,
    /// 802.1X: needs more than a passphrase (not joined from the menu).
    pub enterprise: bool,
    /// A saved profile exists.
    pub known: bool,
    pub active: bool,
    /// "WPA2", "WPA3", "WEP" or empty.
    pub security: String,
    pub band: Option<&'static str>,
    /// The backend's handle: an access point or network object path, or empty.
    pub id: String,
    /// It does not tell its name: joined by asking for it.
    pub hidden: bool,
}

impl Network {
    pub fn level(&self) -> u8 {
        link::signal_level(self.strength)
    }
}

/// A saved profile.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Saved {
    pub ssid: String,
    pub autoconnect: bool,
    /// The backend's handle: a profile path, a known-network path or a network id.
    pub id: String,
}

/// The link in use.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Connection {
    pub ssid: String,
    pub strength: u8,
    pub security: String,
    pub band: Option<&'static str>,
    pub ip4: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// A manager answers.
    pub available: bool,
    /// Why not, when not; empty when there is no manager.
    pub reason: String,
    /// "NetworkManager", "iwd" or "wpa_supplicant".
    pub backend: &'static str,
    /// A wireless device exists.
    pub present: bool,
    /// The radio is on.
    pub enabled: bool,
    /// Not blocked by a hardware switch.
    pub hardware_enabled: bool,
    pub interfaces: Vec<String>,
    pub connection: Option<Connection>,
    pub networks: Vec<Network>,
    pub saved: Vec<Saved>,
    /// Wired links (from the kernel).
    pub wired: Vec<link::Iface>,
}

impl Status {
    fn sort(&mut self) {
        // One row per name: the strongest access point, the one in use first.
        let mut best: Vec<Network> = Vec::new();
        for n in self.networks.drain(..) {
            if n.ssid.is_empty() {
                continue;
            }
            match best.iter_mut().find(|b| b.ssid == n.ssid) {
                Some(b) if (n.active, n.strength) > (b.active, b.strength) => *b = n,
                Some(_) => {}
                None => best.push(n),
            }
        }
        best.sort_by(|a, b| b.active.cmp(&a.active).then(b.strength.cmp(&a.strength)).then(a.ssid.cmp(&b.ssid)));
        for n in &mut best {
            n.known |= self.saved.iter().any(|s| s.ssid == n.ssid);
        }
        self.networks = best;
        self.wired = link::interfaces().into_iter().filter(|i| !i.wireless).collect();
    }
}

/// A Wi-Fi manager. Errors are short sentences for a toast.
pub trait Manager: Send {
    fn status(&mut self) -> Status;
    fn scan(&mut self) -> Result<(), String>;
    /// Joins `net` (a passphrase for a secured network not yet saved), waiting
    /// until it is up or has failed.
    fn connect(&mut self, net: &Network, password: Option<&str>) -> Result<(), String>;
    fn disconnect(&mut self) -> Result<(), String>;
    fn forget(&mut self, saved: &Saved) -> Result<(), String>;
    fn set_enabled(&mut self, on: bool) -> Result<(), String>;
    /// Sleeps until the manager reports a change or `wait` passes; true on a change.
    fn wait_change(&mut self, wait: Duration) -> bool;
}

/// The manager this machine runs, or the status that says why there is none.
pub fn open() -> Result<Box<dyn Manager>, Box<Status>> {
    if let Ok(mut bus) = Bus::system() {
        if bus.has_owner(NM) {
            let _ = bus.add_match(&format!("type='signal',sender='{NM}'"));
            return Ok(Box::new(Nm { bus }));
        }
        if bus.has_owner(IWD) {
            let _ = bus.add_match(&format!("type='signal',sender='{IWD}'"));
            return Ok(Box::new(Iwd { bus, agent: None }));
        }
    }
    match Wpa::open() {
        Ok(w) => Ok(Box::new(w)),
        Err(reason) => {
            let mut s = Status { reason, hardware_enabled: true, ..Default::default() };
            s.present = link::interfaces().iter().any(|i| i.wireless);
            s.sort();
            Err(Box::new(s))
        }
    }
}

pub fn band(freq_mhz: u32) -> Option<&'static str> {
    match freq_mhz {
        2400..=2500 => Some("2.4 GHz"),
        4900..=5900 => Some("5 GHz"),
        5925..=7125 => Some("6 GHz"),
        _ => None,
    }
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

// ---------- NetworkManager ----------

const NM: &str = "org.freedesktop.NetworkManager";
const NM_ROOT: &str = "/org/freedesktop/NetworkManager";
const NM_DEV: &str = "org.freedesktop.NetworkManager.Device";
const NM_WIFI: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const NM_AP: &str = "org.freedesktop.NetworkManager.AccessPoint";
const NM_SETTINGS: &str = "/org/freedesktop/NetworkManager/Settings";

struct Nm {
    bus: Bus,
}

/// "WPA2" and the like from an access point's flags.
fn nm_security(flags: i64, wpa: i64, rsn: i64) -> (bool, bool, String) {
    let enterprise = (wpa | rsn) & 0x200 != 0;
    let sae = rsn & 0x400 != 0;
    let s = if sae {
        "WPA3"
    } else if rsn != 0 {
        "WPA2"
    } else if wpa != 0 {
        "WPA"
    } else if flags & 1 != 0 {
        "WEP"
    } else {
        ""
    };
    (!s.is_empty(), enterprise, if enterprise { format!("{s} 802.1X") } else { s.to_string() })
}

impl Nm {
    fn wifi_device(&mut self) -> Option<String> {
        let devs = self.bus.get_prop(NM, NM_ROOT, NM, "Devices").ok()?;
        devs.strings().into_iter().find(|d| self.bus.get_prop(NM, d, NM_DEV, "DeviceType").ok().and_then(|v| v.as_i64()) == Some(2))
    }

    fn profiles(&mut self) -> Vec<Saved> {
        let Ok(r) = self.bus.call(NM, NM_SETTINGS, "org.freedesktop.NetworkManager.Settings", "ListConnections", vec![]) else { return Vec::new() };
        let mut out = Vec::new();
        for p in r.first().map(Value::strings).unwrap_or_default() {
            let Ok(s) = self.bus.call(NM, &p, "org.freedesktop.NetworkManager.Settings.Connection", "GetSettings", vec![]) else { continue };
            let Some(s) = s.first() else { continue };
            let conn = s.get("connection");
            if conn.and_then(|c| c.get("type")).and_then(Value::as_str) != Some("802-11-wireless") {
                continue;
            }
            let ssid = s.get("802-11-wireless").and_then(|w| w.get("ssid")).map(|v| String::from_utf8_lossy(&v.as_bytes()).into_owned()).unwrap_or_default();
            let autoconnect = conn.and_then(|c| c.get("autoconnect")).and_then(Value::as_bool).unwrap_or(true);
            out.push(Saved { ssid, autoconnect, id: p });
        }
        out
    }

    fn device_state(&mut self, dev: &str) -> i64 {
        self.bus.get_prop(NM, dev, NM_DEV, "State").ok().and_then(|v| v.as_i64()).unwrap_or(0)
    }
}

impl Manager for Nm {
    fn status(&mut self) -> Status {
        let mut s = Status { available: true, backend: "NetworkManager", hardware_enabled: true, ..Default::default() };
        let root = match self.bus.get_all(NM, NM_ROOT, NM) {
            Ok(r) => r,
            Err(e) => {
                return Status { reason: e.to_string(), ..Default::default() };
            }
        };
        s.enabled = root.get("WirelessEnabled").and_then(Value::as_bool).unwrap_or(false);
        s.hardware_enabled = root.get("WirelessHardwareEnabled").and_then(Value::as_bool).unwrap_or(true);
        s.saved = self.profiles();
        for dev in root.get("Devices").map(Value::strings).unwrap_or_default() {
            let Ok(d) = self.bus.get_all(NM, &dev, NM_DEV) else { continue };
            if d.get("DeviceType").and_then(Value::as_i64) != Some(2) {
                continue;
            }
            s.present = true;
            s.interfaces.push(d.get("Interface").and_then(Value::as_str).unwrap_or("").to_string());
            let Ok(w) = self.bus.get_all(NM, &dev, NM_WIFI) else { continue };
            let active = w.get("ActiveAccessPoint").and_then(Value::as_str).unwrap_or("/").to_string();
            for ap in w.get("AccessPoints").map(Value::strings).unwrap_or_default() {
                let Ok(a) = self.bus.get_all(NM, &ap, NM_AP) else { continue };
                let g = |k: &str| a.get(k).and_then(Value::as_i64).unwrap_or(0);
                let (secured, enterprise, security) = nm_security(g("Flags"), g("WpaFlags"), g("RsnFlags"));
                let n = Network {
                    ssid: String::from_utf8_lossy(&a.get("Ssid").map(Value::as_bytes).unwrap_or_default()).into_owned(),
                    strength: g("Strength").clamp(0, 100) as u8,
                    secured,
                    enterprise,
                    known: false,
                    active: ap == active,
                    security,
                    band: band(g("Frequency") as u32),
                    id: ap.clone(),
                    hidden: false,
                };
                if n.active {
                    let ip4 = d
                        .get("Ip4Config")
                        .and_then(Value::as_str)
                        .filter(|p| *p != "/")
                        .and_then(|p| self.bus.get_prop(NM, p, "org.freedesktop.NetworkManager.IP4Config", "AddressData").ok())
                        .and_then(|v| v.items().first().and_then(|a| a.get("address")).and_then(Value::as_str).map(str::to_string));
                    s.connection = Some(Connection { ssid: n.ssid.clone(), strength: n.strength, security: n.security.clone(), band: n.band, ip4 });
                }
                s.networks.push(n);
            }
        }
        s.sort();
        s
    }

    fn scan(&mut self) -> Result<(), String> {
        let dev = self.wifi_device().ok_or("no Wi-Fi device")?;
        self.bus.call(NM, &dev, NM_WIFI, "RequestScan", vec![Value::dict(vec![])]).map(|_| ()).map_err(err)
    }

    fn connect(&mut self, net: &Network, password: Option<&str>) -> Result<(), String> {
        let dev = self.wifi_device().ok_or("no Wi-Fi device")?;
        let ap = if net.id.is_empty() { "/".to_string() } else { net.id.clone() };
        let profile = self.profiles().into_iter().find(|p| p.ssid == net.ssid);
        let mut added = None;
        if let (Some(p), None) = (&profile, password) {
            self.bus
                .call(NM, NM_ROOT, NM, "ActivateConnection", vec![Value::path(&p.id), Value::path(&dev), Value::path(&ap)])
                .map_err(err)?;
        } else {
            let inner = Ty::Array(Box::new(Ty::Entry(Box::new(Ty::Str), Box::new(Ty::Var))));
            let mut groups = Vec::new();
            if let Some(pw) = password {
                groups.push(Value::Entry(
                    Box::new(Value::str("802-11-wireless-security")),
                    Box::new(Value::dict(vec![("key-mgmt", Value::str("wpa-psk")), ("psk", Value::str(pw))])),
                ));
            }
            if net.hidden {
                // With no access point to look at, NetworkManager needs the name.
                groups.push(Value::Entry(
                    Box::new(Value::str("802-11-wireless")),
                    Box::new(Value::dict(vec![("ssid", Value::bytes(net.ssid.as_bytes())), ("hidden", Value::Bool(true))])),
                ));
            }
            let settings = Value::Array(Ty::Entry(Box::new(Ty::Str), Box::new(inner)), groups);
            let r = self.bus.call(NM, NM_ROOT, NM, "AddAndActivateConnection", vec![settings, Value::path(&dev), Value::path(&ap)]).map_err(err)?;
            added = r.first().and_then(Value::as_str).map(str::to_string);
        }
        // Wait for the device to be activated (100) or to give up (failed 120,
        // disconnected 30 after having tried).
        let until = Instant::now() + Duration::from_secs(40);
        let mut tried = false;
        while Instant::now() < until {
            match self.device_state(&dev) {
                100 => return Ok(()),
                120 => break,
                30 if tried => break,
                40..=90 => tried = true,
                _ => {}
            }
            let _ = self.bus.wait_signals(Duration::from_millis(500));
        }
        if let Some(p) = added {
            // A new profile that never worked (a wrong passphrase) is not kept.
            let _ = self.bus.call(NM, &p, "org.freedesktop.NetworkManager.Settings.Connection", "Delete", vec![]);
        }
        Err(format!("could not join {}", net.ssid))
    }

    fn disconnect(&mut self) -> Result<(), String> {
        let dev = self.wifi_device().ok_or("no Wi-Fi device")?;
        self.bus.call(NM, &dev, NM_DEV, "Disconnect", vec![]).map(|_| ()).map_err(err)
    }

    fn forget(&mut self, saved: &Saved) -> Result<(), String> {
        self.bus.call(NM, &saved.id, "org.freedesktop.NetworkManager.Settings.Connection", "Delete", vec![]).map(|_| ()).map_err(err)
    }

    fn set_enabled(&mut self, on: bool) -> Result<(), String> {
        self.bus.set_prop(NM, NM_ROOT, NM, "WirelessEnabled", Value::Bool(on)).map_err(err)
    }

    fn wait_change(&mut self, wait: Duration) -> bool {
        self.bus.wait_signals(wait).is_ok_and(|v| !v.is_empty())
    }
}

// ---------- iwd ----------

const IWD: &str = "net.connman.iwd";
const AGENT_PATH: &str = "/org/lite/iwd_agent";

struct Iwd {
    bus: Bus,
    /// The passphrase the agent hands to iwd during a connect.
    agent: Option<Arc<Mutex<Option<String>>>>,
}

impl Iwd {
    /// The objects carrying `iface`, as (path, properties).
    fn objects(&mut self, iface: &str) -> Vec<(String, Value)> {
        let Ok(all) = self.bus.managed_objects(IWD, "/") else { return Vec::new() };
        all.entries().filter_map(|(path, ifaces)| ifaces.get(iface).map(|p| (path.to_string(), p.clone()))).collect()
    }

    fn station(&mut self) -> Option<String> {
        self.objects("net.connman.iwd.Station").into_iter().next().map(|(p, _)| p)
    }

    fn ensure_agent(&mut self) -> Arc<Mutex<Option<String>>> {
        if let Some(a) = &self.agent {
            return a.clone();
        }
        let pass: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let p = pass.clone();
        self.bus.set_handler(Box::new(move |m| {
            if m.path != AGENT_PATH {
                return None;
            }
            Some(match m.member.as_str() {
                "RequestPassphrase" => match p.lock().ok().and_then(|g| g.clone()) {
                    Some(pw) => Ok(vec![Value::str(pw)]),
                    None => Err(("net.connman.iwd.Agent.Error.Canceled".into(), "no passphrase".into())),
                },
                _ => Ok(vec![]),
            })
        }));
        let _ = self.bus.call(IWD, "/net/connman/iwd", "net.connman.iwd.AgentManager", "RegisterAgent", vec![Value::path(AGENT_PATH)]);
        self.agent = Some(pass.clone());
        pass
    }
}

impl Manager for Iwd {
    fn status(&mut self) -> Status {
        let mut s = Status { available: true, backend: "iwd", hardware_enabled: true, ..Default::default() };
        let Ok(all) = self.bus.managed_objects(IWD, "/") else {
            return Status { reason: "iwd does not answer".into(), ..Default::default() };
        };
        let rf = crate::rfkill::state(crate::rfkill::Radio::Wlan);
        s.hardware_enabled = !rf.hard;
        let mut strengths: Vec<(String, i64)> = Vec::new();
        let mut station_path = None;
        for (path, ifaces) in all.entries() {
            if let Some(d) = ifaces.get("net.connman.iwd.Device") {
                s.present = true;
                s.enabled |= d.get("Powered").and_then(Value::as_bool).unwrap_or(false);
                s.interfaces.push(d.get("Name").and_then(Value::as_str).unwrap_or("").to_string());
            }
            if ifaces.get("net.connman.iwd.Station").is_some() {
                station_path = Some(path.to_string());
            }
            if let Some(k) = ifaces.get("net.connman.iwd.KnownNetwork") {
                s.saved.push(Saved {
                    ssid: k.get("Name").and_then(Value::as_str).unwrap_or("").to_string(),
                    autoconnect: k.get("AutoConnect").and_then(Value::as_bool).unwrap_or(true),
                    id: path.to_string(),
                });
            }
        }
        if let Some(st) = station_path {
            if let Ok(r) = self.bus.call(IWD, &st, "net.connman.iwd.Station", "GetOrderedNetworks", vec![]) {
                for e in r.first().map(Value::items).unwrap_or(&[]) {
                    if let (Some(p), Some(v)) = (e.items().first().and_then(Value::as_str), e.items().get(1).and_then(Value::as_i64)) {
                        strengths.push((p.to_string(), v));
                    }
                }
            }
        }
        for (path, ifaces) in all.entries() {
            let Some(n) = ifaces.get("net.connman.iwd.Network") else { continue };
            let ty = n.get("Type").and_then(Value::as_str).unwrap_or("open");
            let strength = strengths.iter().find(|(p, _)| p == path).map(|(_, v)| link::dbm_percent((*v / 100) as i32));
            let Some(strength) = strength else { continue }; // not in range any more
            let net = Network {
                ssid: n.get("Name").and_then(Value::as_str).unwrap_or("").to_string(),
                strength,
                secured: ty != "open",
                enterprise: ty == "8021x",
                known: n.get("KnownNetwork").and_then(Value::as_str).is_some_and(|k| k != "/"),
                active: n.get("Connected").and_then(Value::as_bool).unwrap_or(false),
                security: match ty {
                    "psk" => "WPA2".into(),
                    "8021x" => "WPA2 802.1X".into(),
                    "wep" => "WEP".into(),
                    _ => String::new(),
                },
                band: None,
                id: path.to_string(),
                hidden: false,
            };
            if net.active {
                s.connection = Some(Connection { ssid: net.ssid.clone(), strength: net.strength, security: net.security.clone(), band: None, ip4: None });
            }
            s.networks.push(net);
        }
        s.sort();
        s
    }

    fn scan(&mut self) -> Result<(), String> {
        let st = self.station().ok_or("no Wi-Fi device")?;
        self.bus.call(IWD, &st, "net.connman.iwd.Station", "Scan", vec![]).map(|_| ()).map_err(err)
    }

    fn connect(&mut self, net: &Network, password: Option<&str>) -> Result<(), String> {
        let pass = self.ensure_agent();
        if let Ok(mut g) = pass.lock() {
            *g = password.map(str::to_string);
        }
        let old = self.bus.timeout;
        self.bus.timeout = Duration::from_secs(60);
        let r = if net.hidden {
            let st = self.station().ok_or("no Wi-Fi device")?;
            self.bus.call(IWD, &st, "net.connman.iwd.Station", "ConnectHiddenNetwork", vec![Value::str(&net.ssid)])
        } else {
            self.bus.call(IWD, &net.id, "net.connman.iwd.Network", "Connect", vec![])
        };
        self.bus.timeout = old;
        if let Ok(mut g) = pass.lock() {
            *g = None;
        }
        r.map(|_| ()).map_err(err)
    }

    fn disconnect(&mut self) -> Result<(), String> {
        let st = self.station().ok_or("no Wi-Fi device")?;
        self.bus.call(IWD, &st, "net.connman.iwd.Station", "Disconnect", vec![]).map(|_| ()).map_err(err)
    }

    fn forget(&mut self, saved: &Saved) -> Result<(), String> {
        self.bus.call(IWD, &saved.id, "net.connman.iwd.KnownNetwork", "Forget", vec![]).map(|_| ()).map_err(err)
    }

    fn set_enabled(&mut self, on: bool) -> Result<(), String> {
        let devs = self.objects("net.connman.iwd.Device");
        if devs.is_empty() {
            return Err("no Wi-Fi device".into());
        }
        if on && crate::rfkill::state(crate::rfkill::Radio::Wlan).soft {
            crate::rfkill::set_blocked(crate::rfkill::Radio::Wlan, false)?;
        }
        for (p, _) in devs {
            self.bus.set_prop(IWD, &p, "net.connman.iwd.Device", "Powered", Value::Bool(on)).map_err(err)?;
        }
        Ok(())
    }

    fn wait_change(&mut self, wait: Duration) -> bool {
        self.bus.wait_signals(wait).is_ok_and(|v| !v.is_empty())
    }
}

// ---------- wpa_supplicant ----------

/// A control socket connection to wpa_supplicant for one interface.
pub struct Ctrl {
    sock: UnixDatagram,
    local: PathBuf,
}

impl Drop for Ctrl {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.local);
    }
}

impl Ctrl {
    pub fn open(server: &std::path::Path) -> std::io::Result<Ctrl> {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let local = dir.join(format!("lite-wpa-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        let _ = std::fs::remove_file(&local);
        let sock = UnixDatagram::bind(&local)?;
        let c = Ctrl { sock, local };
        c.sock.connect(server)?;
        c.sock.set_read_timeout(Some(Duration::from_secs(4)))?;
        Ok(c)
    }

    /// Sends a command and returns its reply (unsolicited `<n>` events skipped).
    pub fn request(&self, cmd: &str) -> std::io::Result<String> {
        self.sock.send(cmd.as_bytes())?;
        let mut buf = vec![0u8; 65536];
        loop {
            let n = self.sock.recv(&mut buf)?;
            let s = String::from_utf8_lossy(&buf[..n]).into_owned();
            if !s.starts_with('<') {
                return Ok(s);
            }
        }
    }

    fn ok(&self, cmd: &str) -> Result<String, String> {
        let r = self.request(cmd).map_err(err)?;
        if r.starts_with("FAIL") || r.starts_with("UNKNOWN COMMAND") {
            Err(format!("wpa_supplicant: {cmd}: {}", r.trim()))
        } else {
            Ok(r)
        }
    }
}

/// Undoes wpa_supplicant's printf escaping of SSIDs (`\xNN`, `\\`, `\"`).
pub fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() {
            match b[i + 1] {
                b'x' if i + 3 < b.len() => {
                    if let Ok(v) = u8::from_str_radix(&s[i + 2..i + 4], 16) {
                        out.push(v);
                        i += 4;
                        continue;
                    }
                }
                b'n' => {
                    out.push(b'\n');
                    i += 2;
                    continue;
                }
                c @ (b'\\' | b'"' | b'e' | b't' | b'r') => {
                    out.push(match c {
                        b'e' => 0x1b,
                        b't' => b'\t',
                        b'r' => b'\r',
                        c => c,
                    });
                    i += 2;
                    continue;
                }
                _ => {}
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `SCAN_RESULTS`: bssid, frequency, signal (dBm), flags, ssid.
pub fn parse_scan_results(text: &str) -> Vec<Network> {
    text.lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.splitn(5, '\t').collect();
            if f.len() < 5 {
                return None;
            }
            let flags = f[3];
            let enterprise = flags.contains("-EAP");
            let security = if flags.contains("SAE") {
                "WPA3"
            } else if flags.contains("WPA2") || flags.contains("RSN") {
                "WPA2"
            } else if flags.contains("WPA") {
                "WPA"
            } else if flags.contains("WEP") {
                "WEP"
            } else {
                ""
            };
            Some(Network {
                ssid: unescape(f[4]),
                strength: link::dbm_percent(f[2].parse().unwrap_or(-100)),
                secured: !security.is_empty(),
                enterprise,
                known: false,
                active: false,
                security: if enterprise { format!("{security} 802.1X") } else { security.to_string() },
                band: band(f[1].parse().unwrap_or(0)),
                id: String::new(),
                hidden: false,
            })
        })
        .collect()
}

/// `LIST_NETWORKS`: id, ssid, bssid, flags.
pub fn parse_list_networks(text: &str) -> Vec<(Saved, bool)> {
    text.lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            if f.len() < 2 {
                return None;
            }
            let flags = f.get(3).copied().unwrap_or("");
            Some((Saved { ssid: unescape(f[1]), autoconnect: !flags.contains("DISABLED"), id: f[0].to_string() }, flags.contains("CURRENT")))
        })
        .collect()
}

/// `key=value` lines (`STATUS`, `SIGNAL_POLL`).
pub fn kv(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|l| l.split_once('=').filter(|(k, _)| *k == key).map(|(_, v)| v.to_string()))
}

struct Wpa {
    ctrl: Ctrl,
    /// A second socket that receives events (`ATTACH`), opened on first wait.
    events: Option<Ctrl>,
    server: PathBuf,
    iface: String,
}

impl Wpa {
    fn open() -> Result<Wpa, String> {
        let dirs = ["/run/wpa_supplicant", "/var/run/wpa_supplicant"];
        let mut denied = false;
        for d in dirs {
            let Ok(rd) = std::fs::read_dir(d) else { continue };
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if name.starts_with("p2p-dev-") {
                    continue;
                }
                let server = e.path();
                match Ctrl::open(&server) {
                    Ok(ctrl) => {
                        if ctrl.request("PING").is_ok_and(|r| r.starts_with("PONG")) {
                            return Ok(Wpa { ctrl, events: None, server, iface: name });
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => denied = true,
                    Err(_) => {}
                }
            }
        }
        Err(if denied {
            "wpa_supplicant: no access to its control socket (ctrl_interface_group)".into()
        } else {
            // No manager at all: the menu says so in the person's language.
            String::new()
        })
    }

    fn wait_state(&self, done: impl Fn(&str) -> bool) -> bool {
        let until = Instant::now() + Duration::from_secs(30);
        let mut seen_assoc = false;
        while Instant::now() < until {
            let st = self.ctrl.request("STATUS").unwrap_or_default();
            let state = kv(&st, "wpa_state").unwrap_or_default();
            if done(&state) {
                return true;
            }
            // Back to disconnected after trying: a refused passphrase.
            if matches!(state.as_str(), "ASSOCIATING" | "ASSOCIATED" | "4WAY_HANDSHAKE" | "GROUP_HANDSHAKE") {
                seen_assoc = true;
            } else if seen_assoc && matches!(state.as_str(), "DISCONNECTED" | "SCANNING" | "INACTIVE") {
                return false;
            }
            std::thread::sleep(Duration::from_millis(400));
        }
        false
    }
}

impl Manager for Wpa {
    fn status(&mut self) -> Status {
        let rf = crate::rfkill::state(crate::rfkill::Radio::Wlan);
        let mut s = Status {
            available: true,
            backend: "wpa_supplicant",
            present: true,
            enabled: !rf.soft && !rf.hard,
            hardware_enabled: !rf.hard,
            interfaces: vec![self.iface.clone()],
            ..Default::default()
        };
        let st = self.ctrl.request("STATUS").unwrap_or_default();
        let list = parse_list_networks(&self.ctrl.request("LIST_NETWORKS").unwrap_or_default());
        s.saved = list.iter().map(|(n, _)| n.clone()).collect();
        s.networks = parse_scan_results(&self.ctrl.request("SCAN_RESULTS").unwrap_or_default());
        if kv(&st, "wpa_state").as_deref() == Some("COMPLETED") {
            let ssid = kv(&st, "ssid").map(|x| unescape(&x)).unwrap_or_default();
            let poll = self.ctrl.request("SIGNAL_POLL").unwrap_or_default();
            let strength = kv(&poll, "RSSI").and_then(|v| v.parse().ok()).map(link::dbm_percent).unwrap_or(0);
            let mut security = String::new();
            for n in &mut s.networks {
                if n.ssid == ssid {
                    n.active = true;
                    n.strength = n.strength.max(strength);
                    security = n.security.clone();
                }
            }
            s.connection = Some(Connection {
                ssid,
                strength,
                security,
                band: kv(&st, "freq").and_then(|f| f.parse().ok()).and_then(band),
                ip4: kv(&st, "ip_address"),
            });
        }
        s.sort();
        s
    }

    fn scan(&mut self) -> Result<(), String> {
        match self.ctrl.request("SCAN").map_err(err)? {
            r if r.starts_with("OK") || r.contains("BUSY") => Ok(()),
            r => Err(format!("wpa_supplicant: SCAN: {}", r.trim())),
        }
    }

    fn connect(&mut self, net: &Network, password: Option<&str>) -> Result<(), String> {
        let list = parse_list_networks(&self.ctrl.request("LIST_NETWORKS").map_err(err)?);
        let known = list.iter().find(|(n, _)| n.ssid == net.ssid).map(|(n, _)| n.id.clone());
        let (id, new) = match (known, password) {
            (Some(id), None) => (id, false),
            (known, _) => {
                if let Some(old) = known {
                    let _ = self.ctrl.ok(&format!("REMOVE_NETWORK {old}"));
                }
                let id = self.ctrl.ok("ADD_NETWORK")?.trim().to_string();
                let hex: String = net.ssid.bytes().map(|b| format!("{b:02x}")).collect();
                self.ctrl.ok(&format!("SET_NETWORK {id} ssid {hex}"))?;
                if net.hidden {
                    self.ctrl.ok(&format!("SET_NETWORK {id} scan_ssid 1"))?;
                }
                match password {
                    Some(pw) => {
                        if pw.contains('"') || pw.contains('\n') {
                            return Err("unsupported character in the passphrase".into());
                        }
                        self.ctrl.ok(&format!("SET_NETWORK {id} psk \"{pw}\""))?;
                    }
                    None => {
                        self.ctrl.ok(&format!("SET_NETWORK {id} key_mgmt NONE"))?;
                    }
                }
                (id, true)
            }
        };
        self.ctrl.ok(&format!("SELECT_NETWORK {id}"))?;
        if self.wait_state(|s| s == "COMPLETED") {
            // SELECT_NETWORK disabled the others: they may join again later.
            let _ = self.ctrl.ok("ENABLE_NETWORK all");
            let _ = self.ctrl.ok("SAVE_CONFIG");
            return Ok(());
        }
        if new {
            let _ = self.ctrl.ok(&format!("REMOVE_NETWORK {id}"));
        }
        let _ = self.ctrl.ok("ENABLE_NETWORK all");
        Err(format!("could not join {}", net.ssid))
    }

    fn disconnect(&mut self) -> Result<(), String> {
        self.ctrl.ok("DISCONNECT").map(|_| ())
    }

    fn forget(&mut self, saved: &Saved) -> Result<(), String> {
        self.ctrl.ok(&format!("REMOVE_NETWORK {}", saved.id))?;
        let _ = self.ctrl.ok("SAVE_CONFIG");
        Ok(())
    }

    fn set_enabled(&mut self, on: bool) -> Result<(), String> {
        crate::rfkill::set_blocked(crate::rfkill::Radio::Wlan, !on)?;
        if on {
            let _ = self.ctrl.ok("RECONNECT");
        }
        Ok(())
    }

    fn wait_change(&mut self, wait: Duration) -> bool {
        if self.events.is_none() {
            if let Ok(c) = Ctrl::open(&self.server) {
                if c.request("ATTACH").is_ok_and(|r| r.starts_with("OK")) {
                    self.events = Some(c);
                }
            }
        }
        let Some(ev) = &self.events else {
            std::thread::sleep(wait);
            return false;
        };
        let _ = ev.sock.set_read_timeout(Some(wait.max(Duration::from_millis(1))));
        let mut buf = [0u8; 4096];
        let mut any = false;
        while let Ok(n) = ev.sock.recv(&mut buf) {
            let msg = String::from_utf8_lossy(&buf[..n]);
            any |= msg.contains("CTRL-EVENT-") || msg.contains("WPA:");
            let _ = ev.sock.set_read_timeout(Some(Duration::from_millis(50)));
        }
        any
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wpa_scan_results() {
        let t = "bssid / frequency / signal level / flags / ssid\n\
                 aa:bb:cc:dd:ee:01\t2437\t-48\t[WPA2-PSK-CCMP][ESS]\tHome\n\
                 aa:bb:cc:dd:ee:02\t5180\t-70\t[WPA2-EAP-CCMP][ESS]\tOffice\n\
                 aa:bb:cc:dd:ee:03\t2412\t-80\t[ESS]\tCaf\\xc3\\xa9\n\
                 aa:bb:cc:dd:ee:04\t5500\t-60\t[RSN-SAE-CCMP][ESS]\tNew\n";
        let n = parse_scan_results(t);
        assert_eq!(n.len(), 4);
        assert_eq!((n[0].ssid.as_str(), n[0].strength, n[0].secured, n[0].band), ("Home", 100, true, Some("2.4 GHz")));
        assert!(n[1].enterprise && n[1].security == "WPA2 802.1X" && n[1].band == Some("5 GHz"));
        assert_eq!((n[2].ssid.as_str(), n[2].secured, n[2].strength), ("Café", false, 40));
        assert_eq!(n[3].security, "WPA3");
    }

    #[test]
    fn wpa_list_and_status() {
        let t = "network id / ssid / bssid / flags\n0\tHome\tany\t[CURRENT]\n1\tOld\tany\t[DISABLED]\n";
        let l = parse_list_networks(t);
        assert_eq!(l.len(), 2);
        assert!(l[0].1 && l[0].0.autoconnect && l[0].0.id == "0");
        assert!(!l[1].0.autoconnect);
        let st = "bssid=aa\nfreq=2437\nssid=Home\nwpa_state=COMPLETED\nip_address=192.168.1.5\n";
        assert_eq!(kv(st, "wpa_state").as_deref(), Some("COMPLETED"));
        assert_eq!(kv(st, "ip_address").as_deref(), Some("192.168.1.5"));
        assert_eq!(unescape(r#"a\"b\\c"#), r#"a"b\c"#);
    }

    #[test]
    fn nm_flags() {
        assert_eq!(nm_security(0, 0, 0), (false, false, String::new()));
        assert_eq!(nm_security(1, 0, 0).2, "WEP");
        assert_eq!(nm_security(1, 0, 0x188).2, "WPA2");
        assert_eq!(nm_security(1, 0, 0x400).2, "WPA3");
        assert!(nm_security(1, 0x200, 0x200).1);
    }

    #[test]
    fn rows_deduplicated_and_ordered() {
        let net = |ssid: &str, strength, active| Network { ssid: ssid.into(), strength, active, ..Default::default() };
        let mut s = Status {
            networks: vec![net("A", 40, false), net("B", 90, false), net("A", 70, false), net("C", 20, true), net("", 99, false)],
            saved: vec![Saved { ssid: "B".into(), autoconnect: true, id: "1".into() }],
            ..Default::default()
        };
        s.sort();
        let names: Vec<_> = s.networks.iter().map(|n| (n.ssid.as_str(), n.strength, n.known)).collect();
        assert_eq!(names, vec![("C", 20, false), ("B", 90, true), ("A", 70, false)]);
    }

    /// A fake wpa_supplicant on a socket pair: the join sequence for a new network.
    #[test]
    fn wpa_join_sequence_on_a_fake_daemon() {
        let dir = std::env::temp_dir().join(format!("lite-sys-wpa-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("wlan0");
        let server = UnixDatagram::bind(&path).unwrap();
        let log = Arc::new(Mutex::new(Vec::<String>::new()));
        let l2 = log.clone();
        let t = std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            let mut state = "DISCONNECTED";
            for _ in 0..40 {
                let Ok((n, from)) = server.recv_from(&mut buf) else { break };
                let cmd = String::from_utf8_lossy(&buf[..n]).into_owned();
                l2.lock().unwrap().push(cmd.clone());
                let reply = match cmd.as_str() {
                    "LIST_NETWORKS" => "network id / ssid / bssid / flags\n".to_string(),
                    "ADD_NETWORK" => "3\n".to_string(),
                    c if c.starts_with("SELECT_NETWORK") => {
                        state = "COMPLETED";
                        "OK\n".to_string()
                    }
                    "STATUS" => format!("wpa_state={state}\nssid=Home\n"),
                    _ => "OK\n".to_string(),
                };
                let _ = server.send_to_addr(reply.as_bytes(), &from);
                if cmd == "SAVE_CONFIG" {
                    break;
                }
            }
        });
        let ctrl = Ctrl::open(&path).unwrap();
        let mut w = Wpa { ctrl, events: None, server: path.clone(), iface: "wlan0".into() };
        let net = Network { ssid: "Home".into(), secured: true, ..Default::default() };
        w.connect(&net, Some("password1")).unwrap();
        t.join().unwrap();
        let log = log.lock().unwrap().clone();
        assert_eq!(
            log,
            vec![
                "LIST_NETWORKS",
                "ADD_NETWORK",
                "SET_NETWORK 3 ssid 486f6d65",
                "SET_NETWORK 3 psk \"password1\"",
                "SELECT_NETWORK 3",
                "STATUS",
                "ENABLE_NETWORK all",
                "SAVE_CONFIG"
            ]
        );
        drop(w);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
