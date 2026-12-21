//! A D-Bus connection that calls and serves.
//!
//! The wire format (`Message`, `Value`) is lite-sys's. This connection adds
//! what a store and a polkit agent need on top of a plain client: replies
//! sent later than the call that asked (a polkit agent answers
//! `BeginAuthentication` only once the user has typed the password), signals
//! sent by a service (the test doubles of PackageKit and apk-polkit-rs), owned
//! names, and any bus address (a private `dbus-daemon` in the tests).
//!
//! Blocking and single-threaded: one Unix socket, read while a call waits for
//! its reply or when [`Conn::next`] is asked for the next incoming message.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

pub use lite_sys::dbus::{Error, Message, Ty, Value, ERROR, METHOD_CALL, METHOD_RETURN, SIGNAL};

pub type Result<T> = std::result::Result<T, Error>;

const DBUS: &str = "org.freedesktop.DBus";
const DBUS_PATH: &str = "/org/freedesktop/DBus";
pub const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

pub struct Conn {
    sock: UnixStream,
    serial: u32,
    rbuf: Vec<u8>,
    /// Signals and calls read while a call waited for its reply.
    queue: VecDeque<Message>,
    /// This connection's unique name (`:1.42`).
    pub unique: String,
    /// How long a call waits for its reply.
    pub timeout: Duration,
}

impl AsFd for Conn {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.sock.as_fd()
    }
}

/// The socket path of a D-Bus address (`unix:path=...` or `unix:abstract=...`;
/// an abstract name starts with NUL).
pub fn address_path(addr: &str) -> Option<String> {
    addr.split(';').find_map(|a| {
        let rest = a.strip_prefix("unix:")?;
        rest.split(',').find_map(|kv| match kv.split_once('=') {
            Some(("path", p)) => Some(unescape_address(p)),
            Some(("abstract", p)) => Some(format!("\0{}", unescape_address(p))),
            _ => None,
        })
    })
}

/// D-Bus addresses escape bytes as `%xx`.
fn unescape_address(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn io_err(e: Error) -> io::Error {
    io::Error::other(e.to_string())
}

impl Conn {
    /// The system bus: `DBUS_SYSTEM_BUS_ADDRESS`, else the standard socket.
    pub fn system() -> io::Result<Conn> {
        match std::env::var("DBUS_SYSTEM_BUS_ADDRESS") {
            Ok(a) if !a.is_empty() => Conn::open(&a),
            _ => Conn::open("unix:path=/run/dbus/system_bus_socket"),
        }
    }

    /// The session bus, from `DBUS_SESSION_BUS_ADDRESS`.
    pub fn session() -> io::Result<Conn> {
        let a = std::env::var("DBUS_SESSION_BUS_ADDRESS").map_err(|_| io::Error::new(io::ErrorKind::NotFound, "no session bus"))?;
        Conn::open(&a)
    }

    /// Connects to `address` and says Hello.
    pub fn open(address: &str) -> io::Result<Conn> {
        let path = address_path(address).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a unix D-Bus address"))?;
        let sock = if let Some(name) = path.strip_prefix('\0') {
            use std::os::linux::net::SocketAddrExt;
            let addr = std::os::unix::net::SocketAddr::from_abstract_name(name.as_bytes())?;
            UnixStream::connect_addr(&addr)?
        } else {
            UnixStream::connect(&path)?
        };
        let mut c = Conn { sock, serial: 0, rbuf: Vec::new(), queue: VecDeque::new(), unique: String::new(), timeout: Duration::from_secs(30) };
        c.sock.set_read_timeout(Some(Duration::from_secs(5)))?;
        c.auth()?;
        c.sock.set_read_timeout(None)?;
        let r = c.call(DBUS, DBUS_PATH, DBUS, "Hello", vec![]).map_err(io_err)?;
        c.unique = r.first().and_then(Value::as_str).unwrap_or("").to_string();
        Ok(c)
    }

    fn auth(&mut self) -> io::Result<()> {
        let uid = std::fs::metadata("/proc/self")?.uid();
        let hex: String = uid.to_string().bytes().map(|b| format!("{b:02x}")).collect();
        self.sock.write_all(format!("\0AUTH EXTERNAL {hex}\r\n").as_bytes())?;
        let mut line = Vec::new();
        let mut c = [0u8; 1];
        while !line.ends_with(b"\r\n") {
            if self.sock.read(&mut c)? == 0 || line.len() > 512 {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, "D-Bus: no answer to AUTH"));
            }
            line.push(c[0]);
        }
        if !line.starts_with(b"OK ") {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "D-Bus: authentication refused"));
        }
        self.sock.write_all(b"BEGIN\r\n")
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.sock.as_fd()
    }

    /// Sends a message as it is; its serial.
    pub fn send(&mut self, m: &Message) -> io::Result<u32> {
        self.serial = self.serial.wrapping_add(1).max(1);
        let s = self.serial;
        self.sock.write_all(&m.encode(s))?;
        Ok(s)
    }

    /// Reads what the socket holds (waiting at most `wait`) into whole messages.
    fn fill(&mut self, wait: Duration) -> io::Result<()> {
        if !poll_in(self.sock.as_fd(), wait)? {
            return Ok(());
        }
        let mut chunk = [0u8; 16384];
        self.sock.set_nonblocking(true)?;
        let r = loop {
            match self.sock.read(&mut chunk) {
                Ok(0) => break Err(io::Error::new(io::ErrorKind::UnexpectedEof, "D-Bus: the bus went away")),
                Ok(n) => self.rbuf.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break Ok(()),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => break Err(e),
            }
        };
        self.sock.set_nonblocking(false)?;
        r
    }

    fn take(&mut self) -> io::Result<Option<Message>> {
        match Message::decode(&self.rbuf)? {
            Some((m, n)) => {
                self.rbuf.drain(..n);
                Ok(Some(m))
            }
            None => Ok(None),
        }
    }

    /// The next incoming signal or method call, waiting at most `wait`
    /// (`None`: nothing came). Replies to no call of ours are dropped.
    pub fn next(&mut self, wait: Duration) -> io::Result<Option<Message>> {
        self.next_of(wait, false)
    }

    /// Like [`Conn::next`], with replies too (to calls sent with
    /// [`Conn::send`], answered later).
    pub fn next_any(&mut self, wait: Duration) -> io::Result<Option<Message>> {
        self.next_of(wait, true)
    }

    fn next_of(&mut self, wait: Duration, replies: bool) -> io::Result<Option<Message>> {
        let until = Instant::now() + wait;
        let mut done = false;
        loop {
            if let Some(m) = self.queue.pop_front() {
                return Ok(Some(m));
            }
            while let Some(m) = self.take()? {
                if replies || m.kind == SIGNAL || m.kind == METHOD_CALL {
                    return Ok(Some(m));
                }
            }
            if done {
                return Ok(None);
            }
            let left = until.saturating_duration_since(Instant::now());
            self.fill(left)?;
            done = left.is_zero() || Instant::now() >= until;
        }
    }

    /// Calls a method and waits for its reply; what else arrives meanwhile is
    /// kept for [`Conn::next`].
    pub fn call(&mut self, dest: &str, path: &str, iface: &str, member: &str, args: Vec<Value>) -> Result<Vec<Value>> {
        let serial = self.send(&Message::call(dest, path, iface, member, args))?;
        let until = Instant::now() + self.timeout;
        loop {
            while let Some(m) = self.take()? {
                match m.kind {
                    METHOD_RETURN | ERROR if m.reply_serial == serial => {
                        if m.kind == ERROR {
                            let message = m.body.first().and_then(Value::as_str).unwrap_or("").to_string();
                            return Err(Error { name: m.error, message });
                        }
                        return Ok(m.body);
                    }
                    SIGNAL | METHOD_CALL => self.queue.push_back(m),
                    _ => {}
                }
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Error { name: "org.freedesktop.DBus.Error.Timeout".into(), message: format!("{member}: no reply") });
            }
            self.fill(left)?;
        }
    }

    /// Calls a method that may run long (apk-polkit-rs installs inside the
    /// call), waiting up to `timeout`; `watch` sees every signal meanwhile
    /// (progress). Incoming method calls are kept for [`Conn::next`].
    #[allow(clippy::too_many_arguments)]
    pub fn call_watch(&mut self, dest: &str, path: &str, iface: &str, member: &str, args: Vec<Value>, timeout: Duration, mut watch: impl FnMut(&Message)) -> Result<Vec<Value>> {
        let serial = self.send(&Message::call(dest, path, iface, member, args))?;
        let until = Instant::now() + timeout;
        loop {
            while let Some(m) = self.take()? {
                match m.kind {
                    METHOD_RETURN | ERROR if m.reply_serial == serial => {
                        if m.kind == ERROR {
                            let message = m.body.first().and_then(Value::as_str).unwrap_or("").to_string();
                            return Err(Error { name: m.error, message });
                        }
                        return Ok(m.body);
                    }
                    SIGNAL => watch(&m),
                    METHOD_CALL => self.queue.push_back(m),
                    _ => {}
                }
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Error { name: "org.freedesktop.DBus.Error.Timeout".into(), message: format!("{member}: no reply") });
            }
            self.fill(left.min(Duration::from_secs(1)))?;
        }
    }

    /// Answers `call` with `body` (nothing when the caller asked for no reply).
    pub fn reply(&mut self, call: &Message, body: Vec<Value>) -> io::Result<()> {
        if call.flags & 1 != 0 {
            return Ok(());
        }
        let m = Message { kind: METHOD_RETURN, reply_serial: call.serial, destination: call.sender.clone(), body, ..Default::default() };
        self.send(&m).map(|_| ())
    }

    /// Answers `call` with the error `name`.
    pub fn reply_error(&mut self, call: &Message, name: &str, text: &str) -> io::Result<()> {
        if call.flags & 1 != 0 {
            return Ok(());
        }
        let m = Message {
            kind: ERROR,
            reply_serial: call.serial,
            destination: call.sender.clone(),
            error: name.into(),
            body: vec![Value::str(text)],
            ..Default::default()
        };
        self.send(&m).map(|_| ())
    }

    /// Sends a signal from `path`.
    pub fn emit(&mut self, path: &str, iface: &str, member: &str, body: Vec<Value>) -> io::Result<()> {
        let m = Message { kind: SIGNAL, path: path.into(), interface: iface.into(), member: member.into(), body, ..Default::default() };
        self.send(&m).map(|_| ())
    }

    /// `PropertiesChanged` for `iface` at `path`.
    pub fn emit_changed(&mut self, path: &str, iface: &str, props: Vec<(&str, Value)>) -> io::Result<()> {
        self.emit(path, PROPERTIES, "PropertiesChanged", vec![Value::str(iface), Value::dict(props), Value::Array(Ty::Str, vec![])])
    }

    /// Takes a well-known name; false when another connection owns it.
    pub fn request_name(&mut self, name: &str) -> Result<bool> {
        // DBUS_NAME_FLAG_DO_NOT_QUEUE: 4. Reply 1: primary owner.
        let r = self.call(DBUS, DBUS_PATH, DBUS, "RequestName", vec![Value::str(name), Value::U32(4)])?;
        Ok(r.first().and_then(Value::as_i64) == Some(1))
    }

    pub fn add_match(&mut self, rule: &str) -> Result<()> {
        self.call(DBUS, DBUS_PATH, DBUS, "AddMatch", vec![Value::str(rule)]).map(|_| ())
    }

    pub fn remove_match(&mut self, rule: &str) -> Result<()> {
        self.call(DBUS, DBUS_PATH, DBUS, "RemoveMatch", vec![Value::str(rule)]).map(|_| ())
    }

    /// Whether `name` has an owner now (the service runs).
    pub fn has_owner(&mut self, name: &str) -> bool {
        self.call(DBUS, DBUS_PATH, DBUS, "NameHasOwner", vec![Value::str(name)]).ok().and_then(|r| r.first().and_then(Value::as_bool)).unwrap_or(false)
    }

    /// The unique name owning `name` (":1.42"), if any.
    pub fn name_owner(&mut self, name: &str) -> Option<String> {
        self.call(DBUS, DBUS_PATH, DBUS, "GetNameOwner", vec![Value::str(name)]).ok().and_then(|r| r.first().and_then(Value::as_str).map(String::from))
    }

    /// Whether `name` is owned or can be started by the bus (a service file).
    pub fn can_reach(&mut self, name: &str) -> bool {
        if self.has_owner(name) {
            return true;
        }
        self.call(DBUS, DBUS_PATH, DBUS, "ListActivatableNames", vec![])
            .ok()
            .and_then(|r| r.into_iter().next())
            .is_some_and(|v| v.items().iter().any(|n| n.as_str() == Some(name)))
    }

    pub fn get_prop(&mut self, dest: &str, path: &str, iface: &str, name: &str) -> Result<Value> {
        let r = self.call(dest, path, PROPERTIES, "Get", vec![Value::str(iface), Value::str(name)])?;
        Ok(r.into_iter().next().map(|v| v.inner().clone()).unwrap_or(Value::Struct(vec![])))
    }

    pub fn get_all(&mut self, dest: &str, path: &str, iface: &str) -> Result<Value> {
        let r = self.call(dest, path, PROPERTIES, "GetAll", vec![Value::str(iface)])?;
        Ok(r.into_iter().next().unwrap_or(Value::Struct(vec![])))
    }
}

/// `as` from strings.
pub fn strings<S: AsRef<str>>(items: &[S]) -> Value {
    Value::Array(Ty::Str, items.iter().map(|s| Value::str(s.as_ref())).collect())
}

/// Waits until `fd` is readable or `wait` passes.
pub fn poll_in(fd: BorrowedFd<'_>, wait: Duration) -> io::Result<bool> {
    use std::os::fd::AsRawFd;
    let mut p = libc::pollfd { fd: fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    let ms = wait.as_millis().min(i32::MAX as u128) as i32;
    loop {
        // SAFETY: one valid pollfd for the duration of the call.
        let r = unsafe { libc::poll(&mut p, 1, ms) };
        if r < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        return Ok(r > 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_addresses() {
        assert_eq!(address_path("unix:path=/run/dbus/system_bus_socket").as_deref(), Some("/run/dbus/system_bus_socket"));
        assert_eq!(address_path("unix:abstract=/tmp/dbus-x,guid=12").as_deref(), Some("\0/tmp/dbus-x"));
        assert_eq!(address_path("tcp:host=x;unix:path=/a%20b").as_deref(), Some("/a b"));
        assert_eq!(address_path("tcp:host=x"), None);
    }
}
