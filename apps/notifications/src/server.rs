//! `org.freedesktop.Notifications` on the session bus (the Desktop
//! Notifications Specification 1.2), for every program that is not one of
//! Lite's apps: Flatpak apps, browsers, `notify-send`.
//!
//! The bus connection is lite-sys's; incoming calls are answered inside its
//! read (`Bus::signals`, from the app's poll loop: no thread). `Notify` gets
//! its id at once and is queued for the window side ([`Server::take`]).

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use lite_sys::dbus::{Bus, Message, Value};

use crate::model::BusNotify;

pub const NAME: &str = "org.freedesktop.Notifications";
pub const PATH: &str = "/org/freedesktop/Notifications";
pub const IFACE: &str = "org.freedesktop.Notifications";

/// Why a notification closed (the specification's reasons).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Closed {
    Expired = 1,
    Dismissed = 2,
    ByCall = 3,
}

pub enum Incoming {
    Notify(u32, BusNotify),
    Close(u32),
}

pub struct Server {
    pub bus: Bus,
    inbox: Arc<Mutex<Vec<Incoming>>>,
    next: Arc<AtomicU32>,
}

fn notify_of(m: &Message) -> BusNotify {
    let b = &m.body;
    let s = |i: usize| b.get(i).and_then(Value::as_str).unwrap_or("").to_string();
    let hints = b.get(6);
    let hint = |k: &str| hints.and_then(|h| h.get(k));
    BusNotify {
        sender: m.sender.clone(),
        app_name: s(0),
        replaces_id: b.get(1).and_then(Value::as_i64).unwrap_or(0).max(0) as u32,
        app_icon: s(2),
        summary: s(3),
        body: s(4),
        actions: b.get(5).map(Value::strings).unwrap_or_default(),
        urgency: hint("urgency").and_then(Value::as_i64).map(|u| u.clamp(0, 2) as u8),
        desktop_entry: hint("desktop-entry").and_then(Value::as_str).unwrap_or("").to_string(),
        transient: hint("transient").and_then(Value::as_bool).unwrap_or(false),
        expire_timeout: b.get(7).and_then(Value::as_i64).unwrap_or(-1) as i32,
    }
}

impl Server {
    /// Connects to the session bus and takes the name; `None` when there is no
    /// session bus or another notification daemon owns the name.
    pub fn start(first_id: u32) -> Option<Server> {
        let mut bus = Bus::session().ok()?;
        let inbox: Arc<Mutex<Vec<Incoming>>> = Arc::default();
        let next = Arc::new(AtomicU32::new(first_id));
        let (ib, nx) = (inbox.clone(), next.clone());
        bus.set_handler(Box::new(move |m: &Message| {
            if m.path != PATH {
                return None;
            }
            match (m.interface.as_str(), m.member.as_str()) {
                (IFACE, "Notify") => {
                    let n = notify_of(m);
                    let id = if n.replaces_id != 0 { n.replaces_id } else { nx.fetch_add(1, Ordering::Relaxed).wrapping_add(1).max(1) };
                    if let Ok(mut q) = ib.lock() {
                        q.push(Incoming::Notify(id, n));
                    }
                    Some(Ok(vec![Value::U32(id)]))
                }
                (IFACE, "CloseNotification") => {
                    let id = m.body.first().and_then(Value::as_i64).unwrap_or(0) as u32;
                    if let Ok(mut q) = ib.lock() {
                        q.push(Incoming::Close(id));
                    }
                    Some(Ok(vec![]))
                }
                (IFACE, "GetCapabilities") => Some(Ok(vec![lite_sys::dbus::Value::Array(lite_sys::dbus::Ty::Str, ["actions", "body", "persistence"].iter().map(|s| Value::str(*s)).collect())])),
                (IFACE, "GetServerInformation") => Some(Ok(vec![Value::str("Lite"), Value::str("Lite"), Value::str(env!("CARGO_PKG_VERSION")), Value::str("1.2")])),
                ("org.freedesktop.DBus.Introspectable", "Introspect") => Some(Ok(vec![Value::str(INTROSPECT)])),
                _ => None,
            }
        }));
        match bus.request_name(NAME) {
            Ok(true) => Some(Server { bus, inbox, next }),
            Ok(false) => {
                eprintln!("lite-notifications: another notification service owns {NAME}");
                None
            }
            Err(e) => {
                eprintln!("lite-notifications: session bus: {e}");
                None
            }
        }
    }

    /// Reads the bus (answering calls); the requests that came. Err when the
    /// bus went away.
    pub fn take(&mut self) -> std::io::Result<Vec<Incoming>> {
        self.bus.signals()?;
        Ok(self.inbox.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default())
    }

    /// Ids handed out by the bus side continue after `id` (a Lite app's).
    pub fn seen_id(&self, id: u32) {
        self.next.fetch_max(id, Ordering::Relaxed);
    }

    pub fn closed(&mut self, id: u32, why: Closed) {
        let _ = self.bus.emit(PATH, IFACE, "NotificationClosed", vec![Value::U32(id), Value::U32(why as u32)]);
    }

    pub fn action(&mut self, id: u32, key: &str) {
        let _ = self.bus.emit(PATH, IFACE, "ActionInvoked", vec![Value::U32(id), Value::str(key)]);
    }
}

const INTROSPECT: &str = r#"<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd">
<node>
 <interface name="org.freedesktop.Notifications">
  <method name="Notify"><arg type="s" direction="in"/><arg type="u" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="as" direction="in"/><arg type="a{sv}" direction="in"/><arg type="i" direction="in"/><arg type="u" direction="out"/></method>
  <method name="CloseNotification"><arg type="u" direction="in"/></method>
  <method name="GetCapabilities"><arg type="as" direction="out"/></method>
  <method name="GetServerInformation"><arg type="s" direction="out"/><arg type="s" direction="out"/><arg type="s" direction="out"/><arg type="s" direction="out"/></method>
  <signal name="NotificationClosed"><arg type="u"/><arg type="u"/></signal>
  <signal name="ActionInvoked"><arg type="u"/><arg type="s"/></signal>
 </interface>
</node>"#;
