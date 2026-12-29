//! A small blocking D-Bus client: the wire format, the system bus, method calls,
//! properties, signals and the few incoming calls an agent answers.
//!
//! No library and no thread: one Unix socket, read when [`Bus::fd`] is readable
//! (signals) or while a call waits for its reply. Messages are little-endian;
//! big-endian ones from the bus are read too. File descriptors are not passed.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

/// A D-Bus type, parsed from a signature.
#[derive(Clone, Debug, PartialEq)]
pub enum Ty {
    Byte,
    Bool,
    I16,
    U16,
    I32,
    U32,
    I64,
    U64,
    F64,
    Str,
    Path,
    Sig,
    Var,
    Fd,
    Array(Box<Ty>),
    Struct(Vec<Ty>),
    Entry(Box<Ty>, Box<Ty>),
}

impl Ty {
    /// Parses one complete type from the start of `s`; returns it and the rest.
    fn parse_one(s: &[u8]) -> Option<(Ty, &[u8])> {
        let (&c, rest) = s.split_first()?;
        Some(match c {
            b'y' => (Ty::Byte, rest),
            b'b' => (Ty::Bool, rest),
            b'n' => (Ty::I16, rest),
            b'q' => (Ty::U16, rest),
            b'i' => (Ty::I32, rest),
            b'u' => (Ty::U32, rest),
            b'x' => (Ty::I64, rest),
            b't' => (Ty::U64, rest),
            b'd' => (Ty::F64, rest),
            b's' => (Ty::Str, rest),
            b'o' => (Ty::Path, rest),
            b'g' => (Ty::Sig, rest),
            b'v' => (Ty::Var, rest),
            b'h' => (Ty::Fd, rest),
            b'a' => {
                let (t, r) = Ty::parse_one(rest)?;
                (Ty::Array(Box::new(t)), r)
            }
            b'(' => {
                let mut fields = Vec::new();
                let mut r = rest;
                while r.first() != Some(&b')') {
                    let (t, n) = Ty::parse_one(r)?;
                    fields.push(t);
                    r = n;
                }
                (Ty::Struct(fields), &r[1..])
            }
            b'{' => {
                let (k, r) = Ty::parse_one(rest)?;
                let (v, r) = Ty::parse_one(r)?;
                if r.first() != Some(&b'}') {
                    return None;
                }
                (Ty::Entry(Box::new(k), Box::new(v)), &r[1..])
            }
            _ => return None,
        })
    }

    /// Every type of a signature, in order.
    pub fn parse(sig: &str) -> Option<Vec<Ty>> {
        let mut out = Vec::new();
        let mut s = sig.as_bytes();
        while !s.is_empty() {
            let (t, r) = Ty::parse_one(s)?;
            out.push(t);
            s = r;
        }
        Some(out)
    }

    pub fn sig(&self) -> String {
        let mut s = String::new();
        self.write_sig(&mut s);
        s
    }

    fn write_sig(&self, s: &mut String) {
        match self {
            Ty::Byte => s.push('y'),
            Ty::Bool => s.push('b'),
            Ty::I16 => s.push('n'),
            Ty::U16 => s.push('q'),
            Ty::I32 => s.push('i'),
            Ty::U32 => s.push('u'),
            Ty::I64 => s.push('x'),
            Ty::U64 => s.push('t'),
            Ty::F64 => s.push('d'),
            Ty::Str => s.push('s'),
            Ty::Path => s.push('o'),
            Ty::Sig => s.push('g'),
            Ty::Var => s.push('v'),
            Ty::Fd => s.push('h'),
            Ty::Array(t) => {
                s.push('a');
                t.write_sig(s);
            }
            Ty::Struct(f) => {
                s.push('(');
                for t in f {
                    t.write_sig(s);
                }
                s.push(')');
            }
            Ty::Entry(k, v) => {
                s.push('{');
                k.write_sig(s);
                v.write_sig(s);
                s.push('}');
            }
        }
    }

    fn align(&self) -> usize {
        match self {
            Ty::Byte | Ty::Sig | Ty::Var => 1,
            Ty::I16 | Ty::U16 => 2,
            Ty::Bool | Ty::I32 | Ty::U32 | Ty::Str | Ty::Path | Ty::Array(_) | Ty::Fd => 4,
            Ty::I64 | Ty::U64 | Ty::F64 | Ty::Struct(_) | Ty::Entry(..) => 8,
        }
    }
}

/// A D-Bus value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Byte(u8),
    Bool(bool),
    I16(i16),
    U16(u16),
    I32(i32),
    U32(u32),
    I64(i64),
    U64(u64),
    F64(f64),
    Str(String),
    Path(String),
    Sig(String),
    Fd(u32),
    /// An array and the type of its elements (needed when it is empty).
    Array(Ty, Vec<Value>),
    Struct(Vec<Value>),
    Entry(Box<Value>, Box<Value>),
    Variant(Box<Value>),
}

impl Value {
    pub fn str(s: impl Into<String>) -> Value {
        Value::Str(s.into())
    }

    pub fn path(s: impl Into<String>) -> Value {
        Value::Path(s.into())
    }

    pub fn var(v: Value) -> Value {
        Value::Variant(Box::new(v))
    }

    /// `ay` from bytes (an SSID).
    pub fn bytes(b: &[u8]) -> Value {
        Value::Array(Ty::Byte, b.iter().map(|&x| Value::Byte(x)).collect())
    }

    /// `a{sv}` from pairs.
    pub fn dict(pairs: Vec<(&str, Value)>) -> Value {
        Value::Array(
            Ty::Entry(Box::new(Ty::Str), Box::new(Ty::Var)),
            pairs.into_iter().map(|(k, v)| Value::Entry(Box::new(Value::str(k)), Box::new(Value::var(v)))).collect(),
        )
    }

    pub fn ty(&self) -> Ty {
        match self {
            Value::Byte(_) => Ty::Byte,
            Value::Bool(_) => Ty::Bool,
            Value::I16(_) => Ty::I16,
            Value::U16(_) => Ty::U16,
            Value::I32(_) => Ty::I32,
            Value::U32(_) => Ty::U32,
            Value::I64(_) => Ty::I64,
            Value::U64(_) => Ty::U64,
            Value::F64(_) => Ty::F64,
            Value::Str(_) => Ty::Str,
            Value::Path(_) => Ty::Path,
            Value::Sig(_) => Ty::Sig,
            Value::Fd(_) => Ty::Fd,
            Value::Array(t, _) => Ty::Array(Box::new(t.clone())),
            Value::Struct(f) => Ty::Struct(f.iter().map(Value::ty).collect()),
            Value::Entry(k, v) => Ty::Entry(Box::new(k.ty()), Box::new(v.ty())),
            Value::Variant(_) => Ty::Var,
        }
    }

    /// The value inside any number of variants.
    pub fn inner(&self) -> &Value {
        match self {
            Value::Variant(v) => v.inner(),
            v => v,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self.inner() {
            Value::Str(s) | Value::Path(s) | Value::Sig(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self.inner() {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// Any integer, widened.
    pub fn as_i64(&self) -> Option<i64> {
        Some(match *self.inner() {
            Value::Byte(v) => v as i64,
            Value::I16(v) => v as i64,
            Value::U16(v) => v as i64,
            Value::I32(v) => v as i64,
            Value::U32(v) => v as i64,
            Value::I64(v) => v,
            Value::U64(v) => v as i64,
            _ => return None,
        })
    }

    pub fn items(&self) -> &[Value] {
        match self.inner() {
            Value::Array(_, v) | Value::Struct(v) => v,
            _ => &[],
        }
    }

    /// `ay` as bytes.
    pub fn as_bytes(&self) -> Vec<u8> {
        self.items().iter().filter_map(|v| v.as_i64().map(|b| b as u8)).collect()
    }

    /// `ao` or `as` as strings.
    pub fn strings(&self) -> Vec<String> {
        self.items().iter().filter_map(|v| v.as_str().map(str::to_string)).collect()
    }

    /// The value of key `k` in a dictionary (`a{s...}` or `a{o...}`), variants unwrapped.
    pub fn get(&self, k: &str) -> Option<&Value> {
        self.items().iter().find_map(|e| match e {
            Value::Entry(key, v) if key.as_str() == Some(k) => Some(v.inner()),
            _ => None,
        })
    }

    /// A dictionary's entries as (key, value) pairs, variants unwrapped.
    pub fn entries(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.items().iter().filter_map(|e| match e {
            Value::Entry(k, v) => Some((k.as_str().unwrap_or(""), v.inner())),
            _ => None,
        })
    }
}

// ---------- marshalling ----------

struct W {
    b: Vec<u8>,
}

impl W {
    fn pad(&mut self, a: usize) {
        while !self.b.len().is_multiple_of(a) {
            self.b.push(0);
        }
    }

    fn u32(&mut self, v: u32) {
        self.pad(4);
        self.b.extend_from_slice(&v.to_le_bytes());
    }

    fn string(&mut self, s: &str) {
        self.u32(s.len() as u32);
        self.b.extend_from_slice(s.as_bytes());
        self.b.push(0);
    }

    fn sig(&mut self, s: &str) {
        self.b.push(s.len() as u8);
        self.b.extend_from_slice(s.as_bytes());
        self.b.push(0);
    }

    fn value(&mut self, v: &Value) {
        match v {
            Value::Byte(x) => self.b.push(*x),
            Value::Bool(x) => self.u32(*x as u32),
            Value::I16(x) => {
                self.pad(2);
                self.b.extend_from_slice(&x.to_le_bytes())
            }
            Value::U16(x) => {
                self.pad(2);
                self.b.extend_from_slice(&x.to_le_bytes())
            }
            Value::I32(x) => {
                self.pad(4);
                self.b.extend_from_slice(&x.to_le_bytes())
            }
            Value::U32(x) | Value::Fd(x) => self.u32(*x),
            Value::I64(x) => {
                self.pad(8);
                self.b.extend_from_slice(&x.to_le_bytes())
            }
            Value::U64(x) => {
                self.pad(8);
                self.b.extend_from_slice(&x.to_le_bytes())
            }
            Value::F64(x) => {
                self.pad(8);
                self.b.extend_from_slice(&x.to_le_bytes())
            }
            Value::Str(s) | Value::Path(s) => self.string(s),
            Value::Sig(s) => self.sig(s),
            Value::Array(t, items) => {
                self.u32(0);
                let len_at = self.b.len() - 4;
                self.pad(t.align());
                let start = self.b.len();
                for i in items {
                    self.value(i);
                }
                let n = (self.b.len() - start) as u32;
                self.b[len_at..len_at + 4].copy_from_slice(&n.to_le_bytes());
            }
            Value::Struct(f) => {
                self.pad(8);
                for x in f {
                    self.value(x);
                }
            }
            Value::Entry(k, v) => {
                self.pad(8);
                self.value(k);
                self.value(v);
            }
            Value::Variant(x) => {
                self.sig(&x.ty().sig());
                self.value(x);
            }
        }
    }
}

struct Rd<'a> {
    b: &'a [u8],
    pos: usize,
    big: bool,
}

impl<'a> Rd<'a> {
    fn pad(&mut self, a: usize) -> Option<()> {
        let p = self.pos.div_ceil(a) * a;
        (p <= self.b.len()).then(|| self.pos = p)
    }

    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.pos..self.pos + n)?;
        self.pos += n;
        Some(s)
    }

    fn n<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.pad(N)?;
        let mut a: [u8; N] = self.take(N)?.try_into().ok()?;
        if self.big {
            a.reverse();
        }
        Some(a)
    }

    fn u32(&mut self) -> Option<u32> {
        self.n::<4>().map(u32::from_le_bytes)
    }

    fn string(&mut self) -> Option<String> {
        let n = self.u32()? as usize;
        let s = String::from_utf8_lossy(self.take(n)?).into_owned();
        self.take(1)?;
        Some(s)
    }

    fn sig(&mut self) -> Option<String> {
        let n = *self.take(1)?.first()? as usize;
        let s = String::from_utf8_lossy(self.take(n)?).into_owned();
        self.take(1)?;
        Some(s)
    }

    fn value(&mut self, t: &Ty, depth: u32) -> Option<Value> {
        if depth > 32 {
            return None;
        }
        Some(match t {
            Ty::Byte => Value::Byte(self.take(1)?[0]),
            Ty::Bool => Value::Bool(self.u32()? != 0),
            Ty::I16 => Value::I16(i16::from_le_bytes(self.n::<2>()?)),
            Ty::U16 => Value::U16(u16::from_le_bytes(self.n::<2>()?)),
            Ty::I32 => Value::I32(i32::from_le_bytes(self.n::<4>()?)),
            Ty::U32 => Value::U32(self.u32()?),
            Ty::Fd => Value::Fd(self.u32()?),
            Ty::I64 => Value::I64(i64::from_le_bytes(self.n::<8>()?)),
            Ty::U64 => Value::U64(u64::from_le_bytes(self.n::<8>()?)),
            Ty::F64 => Value::F64(f64::from_le_bytes(self.n::<8>()?)),
            Ty::Str => Value::Str(self.string()?),
            Ty::Path => Value::Path(self.string()?),
            Ty::Sig => Value::Sig(self.sig()?),
            Ty::Array(et) => {
                let n = self.u32()? as usize;
                self.pad(et.align())?;
                let end = self.pos.checked_add(n)?;
                if end > self.b.len() {
                    return None;
                }
                let mut items = Vec::new();
                while self.pos < end {
                    items.push(self.value(et, depth + 1)?);
                }
                Value::Array((**et).clone(), items)
            }
            Ty::Struct(f) => {
                self.pad(8)?;
                Value::Struct(f.iter().map(|t| self.value(t, depth + 1)).collect::<Option<_>>()?)
            }
            Ty::Entry(k, v) => {
                self.pad(8)?;
                Value::Entry(Box::new(self.value(k, depth + 1)?), Box::new(self.value(v, depth + 1)?))
            }
            Ty::Var => {
                let s = self.sig()?;
                let mut ts = Ty::parse(&s)?;
                if ts.len() != 1 {
                    return None;
                }
                Value::Variant(Box::new(self.value(&ts.remove(0), depth + 1)?))
            }
        })
    }
}

pub const METHOD_CALL: u8 = 1;
pub const METHOD_RETURN: u8 = 2;
pub const ERROR: u8 = 3;
pub const SIGNAL: u8 = 4;

/// A message, as read from the bus or to be sent.
#[derive(Clone, Debug, Default)]
pub struct Message {
    pub kind: u8,
    pub flags: u8,
    pub serial: u32,
    pub reply_serial: u32,
    pub path: String,
    pub interface: String,
    pub member: String,
    pub error: String,
    pub destination: String,
    pub sender: String,
    pub body: Vec<Value>,
}

impl Message {
    pub fn call(dest: &str, path: &str, iface: &str, member: &str, body: Vec<Value>) -> Message {
        Message {
            kind: METHOD_CALL,
            destination: dest.into(),
            path: path.into(),
            interface: iface.into(),
            member: member.into(),
            body,
            ..Default::default()
        }
    }

    /// The bytes of the message with `serial`.
    pub fn encode(&self, serial: u32) -> Vec<u8> {
        let mut body = W { b: Vec::new() };
        for v in &self.body {
            body.value(v);
        }
        let sig: String = self.body.iter().map(|v| v.ty().sig()).collect();
        let mut fields: Vec<Value> = Vec::new();
        let mut field = |code: u8, v: Value| fields.push(Value::Struct(vec![Value::Byte(code), Value::var(v)]));
        if !self.path.is_empty() {
            field(1, Value::path(&self.path));
        }
        if !self.interface.is_empty() {
            field(2, Value::str(&self.interface));
        }
        if !self.member.is_empty() {
            field(3, Value::str(&self.member));
        }
        if !self.error.is_empty() {
            field(4, Value::str(&self.error));
        }
        if self.reply_serial != 0 {
            field(5, Value::U32(self.reply_serial));
        }
        if !self.destination.is_empty() {
            field(6, Value::str(&self.destination));
        }
        if !sig.is_empty() {
            field(8, Value::Sig(sig));
        }
        let mut w = W { b: vec![b'l', self.kind, self.flags, 1] };
        w.u32(body.b.len() as u32);
        w.u32(serial);
        w.value(&Value::Array(Ty::Struct(vec![Ty::Byte, Ty::Var]), fields));
        w.pad(8);
        w.b.extend_from_slice(&body.b);
        w.b
    }

    /// Reads one message from the start of `b`: the message and its length, or
    /// `None` while `b` holds less than a whole one. Malformed input is an error.
    pub fn decode(b: &[u8]) -> io::Result<Option<(Message, usize)>> {
        if b.len() < 16 {
            return Ok(None);
        }
        let big = match b[0] {
            b'l' => false,
            b'B' => true,
            _ => return Err(bad("endianness")),
        };
        let word = |i: usize| {
            let a: [u8; 4] = b[i..i + 4].try_into().unwrap();
            if big {
                u32::from_be_bytes(a)
            } else {
                u32::from_le_bytes(a)
            }
        };
        let body_len = word(4) as usize;
        let fields_len = word(12) as usize;
        let head = (16 + fields_len).div_ceil(8) * 8;
        let total = head.checked_add(body_len).ok_or_else(|| bad("length"))?;
        if total > 64 << 20 {
            return Err(bad("too long"));
        }
        if b.len() < total {
            return Ok(None);
        }
        let mut m = Message { kind: b[1], flags: b[2], serial: word(8), ..Default::default() };
        let mut r = Rd { b: &b[..head], pos: 12, big };
        let fields = r.value(&Ty::Array(Box::new(Ty::Struct(vec![Ty::Byte, Ty::Var]))), 0).ok_or_else(|| bad("header"))?;
        let mut sig = String::new();
        for f in fields.items() {
            let (Some(code), Some(v)) = (f.items().first().and_then(Value::as_i64), f.items().get(1)) else { continue };
            let s = || v.as_str().unwrap_or("").to_string();
            match code {
                1 => m.path = s(),
                2 => m.interface = s(),
                3 => m.member = s(),
                4 => m.error = s(),
                5 => m.reply_serial = v.as_i64().unwrap_or(0) as u32,
                6 => m.destination = s(),
                7 => m.sender = s(),
                8 => sig = s(),
                _ => {}
            }
        }
        let types = Ty::parse(&sig).ok_or_else(|| bad("signature"))?;
        let mut r = Rd { b: &b[head..total], pos: 0, big };
        for t in &types {
            m.body.push(r.value(t, 0).ok_or_else(|| bad("body"))?);
        }
        Ok(Some((m, total)))
    }
}

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("D-Bus: bad message ({what})"))
}

/// A D-Bus error reply or a transport failure, as text.
#[derive(Clone, Debug)]
pub struct Error {
    /// The D-Bus error name (`org.freedesktop.DBus.Error.AccessDenied`), or empty.
    pub name: String,
    pub message: String,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.message.is_empty() {
            f.write_str(&self.name)
        } else {
            f.write_str(&self.message)
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Error {
        Error { name: String::new(), message: e.to_string() }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// What an incoming method call gets back: a reply body or an error name and text.
pub type Answer = std::result::Result<Vec<Value>, (String, String)>;

/// Answers incoming method calls (an agent). `None` for calls it does not know.
pub type Handler = Box<dyn FnMut(&Message) -> Option<Answer> + Send>;

pub struct Bus {
    sock: UnixStream,
    serial: u32,
    rbuf: Vec<u8>,
    /// Signals read while waiting for a reply.
    inbox: VecDeque<Message>,
    pub unique: String,
    handler: Option<Handler>,
    /// Descriptors that came with messages, when this connection takes them.
    fds: Option<VecDeque<OwnedFd>>,
    /// How long a call waits for its reply.
    pub timeout: Duration,
}

impl AsFd for Bus {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.sock.as_fd()
    }
}

fn address_path(addr: &str) -> Option<String> {
    addr.split(';').find_map(|a| {
        let rest = a.strip_prefix("unix:")?;
        rest.split(',').find_map(|kv| match kv.split_once('=') {
            Some(("path", p)) => Some(p.to_string()),
            Some(("abstract", p)) => Some(format!("\0{p}")),
            _ => None,
        })
    })
}

impl Bus {
    /// The system bus (NetworkManager, iwd, BlueZ live there).
    pub fn system() -> io::Result<Bus> {
        Bus::open(&Bus::system_path(), false)
    }

    /// The system bus on a connection that takes file descriptors
    /// ([`Bus::call_fd`]).
    pub fn system_with_fds() -> io::Result<Bus> {
        Bus::open(&Bus::system_path(), true)
    }

    fn system_path() -> String {
        let path = std::env::var("DBUS_SYSTEM_BUS_ADDRESS")
            .ok()
            .and_then(|a| address_path(&a))
            .unwrap_or_else(|| "/run/dbus/system_bus_socket".into());
        path
    }

    /// The session bus, from `DBUS_SESSION_BUS_ADDRESS`.
    pub fn session() -> io::Result<Bus> {
        let addr = std::env::var("DBUS_SESSION_BUS_ADDRESS").map_err(|_| io::Error::new(io::ErrorKind::NotFound, "no session bus"))?;
        let path = address_path(&addr).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no unix session bus"))?;
        Bus::open(&path, false)
    }

    fn open(path: &str, fds: bool) -> io::Result<Bus> {
        let sock = if let Some(name) = path.strip_prefix('\0') {
            #[cfg(target_os = "android")]
            use std::os::android::net::SocketAddrExt;
            #[cfg(not(target_os = "android"))]
            use std::os::linux::net::SocketAddrExt;
            let addr = std::os::unix::net::SocketAddr::from_abstract_name(name.as_bytes())?;
            UnixStream::connect_addr(&addr)?
        } else {
            UnixStream::connect(path)?
        };
        let mut bus = Bus { sock, serial: 0, rbuf: Vec::new(), inbox: VecDeque::new(), unique: String::new(), handler: None, fds: fds.then(VecDeque::new), timeout: Duration::from_secs(25) };
        bus.sock.set_read_timeout(Some(Duration::from_secs(5)))?;
        bus.auth()?;
        bus.sock.set_read_timeout(None)?;
        let r = bus.call("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "Hello", vec![]).map_err(|e| io::Error::other(e.to_string()))?;
        bus.unique = r.first().and_then(Value::as_str).unwrap_or("").to_string();
        Ok(bus)
    }

    fn auth(&mut self) -> io::Result<()> {
        let uid = std::fs::metadata("/proc/self")?.uid();
        let hex: String = uid.to_string().bytes().map(|b| format!("{b:02x}")).collect();
        self.sock.write_all(format!("\0AUTH EXTERNAL {hex}\r\n").as_bytes())?;
        if !self.auth_line()?.starts_with(b"OK ") {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "D-Bus: authentication refused"));
        }
        if self.fds.is_some() {
            self.sock.write_all(b"NEGOTIATE_UNIX_FD\r\n")?;
            if !self.auth_line()?.starts_with(b"AGREE_UNIX_FD") {
                self.fds = None;
            }
        }
        self.sock.write_all(b"BEGIN\r\n")
    }

    fn auth_line(&mut self) -> io::Result<Vec<u8>> {
        let mut line = Vec::new();
        let mut c = [0u8; 1];
        while !line.ends_with(b"\r\n") {
            if self.sock.read(&mut c)? == 0 || line.len() > 512 {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, "D-Bus: no answer to AUTH"));
            }
            line.push(c[0]);
        }
        Ok(line)
    }

    /// Who answers incoming method calls (an agent object).
    pub fn set_handler(&mut self, h: Handler) {
        self.handler = Some(h);
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.sock.as_fd()
    }

    fn send(&mut self, m: &Message) -> io::Result<u32> {
        self.serial = self.serial.wrapping_add(1).max(1);
        let s = self.serial;
        self.sock.write_all(&m.encode(s))?;
        Ok(s)
    }

    /// One read, taking along the descriptors when this connection takes them.
    fn receive(&mut self, chunk: &mut [u8]) -> io::Result<usize> {
        let Some(fds) = self.fds.as_mut() else { return self.sock.read(chunk) };
        // Room for the few descriptors a reply brings, aligned as cmsghdr wants.
        let mut ctl = [0u64; 32];
        let mut iov = libc::iovec { iov_base: chunk.as_mut_ptr().cast(), iov_len: chunk.len() };
        // SAFETY: an all-zero msghdr is valid; its pointers live until recvmsg returns.
        let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = ctl.as_mut_ptr().cast();
        msg.msg_controllen = std::mem::size_of_val(&ctl) as _;
        // SAFETY: see above; the kernel writes at most the given lengths.
        let n = unsafe { libc::recvmsg(self.sock.as_raw_fd(), &mut msg, libc::MSG_CMSG_CLOEXEC) };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: walks the control messages the kernel just wrote; each
        // descriptor in SCM_RIGHTS is new and owned by nobody else.
        unsafe {
            let mut c = libc::CMSG_FIRSTHDR(&msg);
            while !c.is_null() {
                if (*c).cmsg_level == libc::SOL_SOCKET && (*c).cmsg_type == libc::SCM_RIGHTS {
                    let bytes = (*c).cmsg_len as usize - libc::CMSG_LEN(0) as usize;
                    let data = libc::CMSG_DATA(c).cast::<libc::c_int>();
                    for i in 0..bytes / std::mem::size_of::<libc::c_int>() {
                        fds.push_back(OwnedFd::from_raw_fd(data.add(i).read_unaligned()));
                    }
                }
                c = libc::CMSG_NXTHDR(&msg, c);
            }
        }
        Ok(n as usize)
    }

    /// A call whose reply is a file descriptor (logind's `Inhibit`), on a
    /// connection of [`Bus::system_with_fds`].
    pub fn call_fd(&mut self, dest: &str, path: &str, iface: &str, member: &str, args: Vec<Value>) -> Result<OwnedFd> {
        self.fds.iter_mut().for_each(VecDeque::clear);
        self.call(dest, path, iface, member, args)?;
        self.fds.as_mut().and_then(VecDeque::pop_front).ok_or_else(|| Error { name: String::new(), message: format!("{member}: no file descriptor") })
    }

    /// Reads what is there (waiting at most `wait`), parsing whole messages into
    /// signals (queued) and incoming calls (answered). Returns replies to calls.
    fn pump(&mut self, wait: Option<Duration>) -> io::Result<Vec<Message>> {
        let mut replies = Vec::new();
        let mut chunk = [0u8; 16384];
        let ready = match wait {
            Some(d) => poll_in(self.sock.as_fd(), d)?,
            None => true,
        };
        if ready {
            self.sock.set_nonblocking(true)?;
            loop {
                match self.receive(&mut chunk) {
                    Ok(0) => {
                        self.sock.set_nonblocking(false)?;
                        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "D-Bus: the bus went away"));
                    }
                    Ok(n) => self.rbuf.extend_from_slice(&chunk[..n]),
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => {
                        self.sock.set_nonblocking(false)?;
                        return Err(e);
                    }
                }
            }
            self.sock.set_nonblocking(false)?;
        }
        while let Some((m, n)) = Message::decode(&self.rbuf)? {
            self.rbuf.drain(..n);
            match m.kind {
                METHOD_RETURN | ERROR => replies.push(m),
                SIGNAL => self.inbox.push_back(m),
                METHOD_CALL => self.answer(&m)?,
                _ => {}
            }
        }
        Ok(replies)
    }

    fn answer(&mut self, call: &Message) -> io::Result<()> {
        let answer = self.handler.as_mut().and_then(|h| h(call));
        if call.flags & 1 != 0 {
            return Ok(()); // no reply expected
        }
        let mut m = Message { reply_serial: call.serial, destination: call.sender.clone(), ..Default::default() };
        match answer {
            Some(Ok(body)) => {
                m.kind = METHOD_RETURN;
                m.body = body;
            }
            Some(Err((name, text))) => {
                m.kind = ERROR;
                m.error = name;
                m.body = vec![Value::str(text)];
            }
            None => {
                m.kind = ERROR;
                m.error = "org.freedesktop.DBus.Error.UnknownMethod".into();
                m.body = vec![Value::str(format!("no method {}", call.member))];
            }
        }
        self.send(&m).map(|_| ())
    }

    /// Calls a method and waits for its reply (incoming calls are answered meanwhile).
    pub fn call(&mut self, dest: &str, path: &str, iface: &str, member: &str, args: Vec<Value>) -> Result<Vec<Value>> {
        let serial = self.send(&Message::call(dest, path, iface, member, args))?;
        let until = Instant::now() + self.timeout;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Error { name: "org.freedesktop.DBus.Error.Timeout".into(), message: format!("{member}: no reply") });
            }
            for r in self.pump(Some(left))? {
                if r.reply_serial != serial {
                    continue;
                }
                if r.kind == ERROR {
                    let message = r.body.first().and_then(Value::as_str).unwrap_or("").to_string();
                    return Err(Error { name: r.error, message });
                }
                return Ok(r.body);
            }
        }
    }

    /// Sends a signal from object `path` (a service's announcements:
    /// `NotificationClosed`, `ActionInvoked`).
    pub fn emit(&mut self, path: &str, iface: &str, member: &str, body: Vec<Value>) -> io::Result<()> {
        let m = Message { kind: SIGNAL, path: path.into(), interface: iface.into(), member: member.into(), body, ..Default::default() };
        self.send(&m).map(|_| ())
    }

    /// Takes the well-known `name` (a service): true when this connection now
    /// owns it, false when another one does (never queued).
    pub fn request_name(&mut self, name: &str) -> Result<bool> {
        // Flag 4: DO_NOT_QUEUE. Reply 1: primary owner, 4: already the owner.
        let r = self.call("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "RequestName", vec![Value::str(name), Value::U32(4)])?;
        Ok(matches!(r.first().and_then(Value::as_i64), Some(1 | 4)))
    }

    /// Asks the bus for the signals that match `rule`.
    pub fn add_match(&mut self, rule: &str) -> Result<()> {
        self.call("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "AddMatch", vec![Value::str(rule)]).map(|_| ())
    }

    /// Whether a name has an owner on the bus (the service runs).
    pub fn has_owner(&mut self, name: &str) -> bool {
        self.call("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "NameHasOwner", vec![Value::str(name)])
            .ok()
            .and_then(|r| r.first().and_then(Value::as_bool))
            .unwrap_or(false)
    }

    /// Whether signals that came in during a call wait for [`Bus::signals`]: a loop
    /// asks before it sleeps on [`Bus::fd`], which says nothing of them.
    pub fn has_signals(&self) -> bool {
        !self.inbox.is_empty()
    }

    /// The signals that arrived, without waiting. Err when the bus went away.
    pub fn signals(&mut self) -> io::Result<Vec<Message>> {
        self.pump(Some(Duration::ZERO))?;
        Ok(self.inbox.drain(..).collect())
    }

    /// Waits up to `wait` for signals.
    pub fn wait_signals(&mut self, wait: Duration) -> io::Result<Vec<Message>> {
        if self.inbox.is_empty() {
            self.pump(Some(wait))?;
        }
        Ok(self.inbox.drain(..).collect())
    }

    pub fn get_prop(&mut self, dest: &str, path: &str, iface: &str, name: &str) -> Result<Value> {
        let r = self.call(dest, path, "org.freedesktop.DBus.Properties", "Get", vec![Value::str(iface), Value::str(name)])?;
        Ok(r.into_iter().next().map(|v| v.inner().clone()).unwrap_or(Value::Struct(vec![])))
    }

    /// Every property of an interface, as an `a{sv}` value (see [`Value::get`]).
    pub fn get_all(&mut self, dest: &str, path: &str, iface: &str) -> Result<Value> {
        let r = self.call(dest, path, "org.freedesktop.DBus.Properties", "GetAll", vec![Value::str(iface)])?;
        Ok(r.into_iter().next().unwrap_or(Value::Struct(vec![])))
    }

    pub fn set_prop(&mut self, dest: &str, path: &str, iface: &str, name: &str, v: Value) -> Result<()> {
        self.call(dest, path, "org.freedesktop.DBus.Properties", "Set", vec![Value::str(iface), Value::str(name), Value::var(v)]).map(|_| ())
    }

    /// `GetManagedObjects`: `a{oa{sa{sv}}}`.
    pub fn managed_objects(&mut self, dest: &str, path: &str) -> Result<Value> {
        let r = self.call(dest, path, "org.freedesktop.DBus.ObjectManager", "GetManagedObjects", vec![])?;
        Ok(r.into_iter().next().unwrap_or(Value::Struct(vec![])))
    }
}

/// Waits until `fd` is readable or `wait` passes.
pub fn poll_in(fd: BorrowedFd<'_>, wait: Duration) -> io::Result<bool> {
    let mut p = libc::pollfd { fd: fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    let ms = wait.as_millis().min(i32::MAX as u128) as i32;
    loop {
        // SAFETY: one valid pollfd.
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
    fn signatures_round_trip() {
        for s in ["a{sa{sv}}", "(yv)", "a(on)", "aay", "oa{sv}", "s", "a{oa{sa{sv}}}"] {
            let t = Ty::parse(s).unwrap();
            assert_eq!(t.iter().map(Ty::sig).collect::<String>(), s);
        }
        assert!(Ty::parse("a{s").is_none());
        assert!(Ty::parse("(i").is_none());
    }

    #[test]
    fn messages_round_trip() {
        let body = vec![
            Value::dict(vec![("psk", Value::str("secret")), ("hidden", Value::Bool(false)), ("ssid", Value::bytes(b"home"))]),
            Value::path("/org/freedesktop/NetworkManager/Devices/3"),
            Value::Array(Ty::Str, vec![]),
            Value::Struct(vec![Value::Byte(7), Value::I64(-5), Value::F64(1.5)]),
            Value::U16(300),
        ];
        let m = Message::call("org.x", "/a/b", "org.x.I", "Do", body.clone());
        let bytes = m.encode(42);
        // The header is padded to 8 bytes; the body is not.
        let fixed = 16 + u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
        assert_eq!(bytes.len() - fixed.next_multiple_of(8), u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize);
        let (d, n) = Message::decode(&bytes).unwrap().unwrap();
        assert_eq!(n, bytes.len());
        assert_eq!(d.serial, 42);
        assert_eq!(d.member, "Do");
        assert_eq!(d.path, "/a/b");
        assert_eq!(d.body, body);
        assert_eq!(d.body[0].get("psk").and_then(Value::as_str), Some("secret"));
        assert_eq!(d.body[0].get("ssid").map(Value::as_bytes), Some(b"home".to_vec()));
        // A partial message waits for the rest.
        assert!(Message::decode(&bytes[..bytes.len() - 1]).unwrap().is_none());
    }

    #[test]
    fn address_parsing() {
        assert_eq!(address_path("unix:path=/run/dbus/system_bus_socket").as_deref(), Some("/run/dbus/system_bus_socket"));
        assert_eq!(address_path("unix:abstract=/tmp/dbus-x,guid=1").as_deref(), Some("\0/tmp/dbus-x"));
        assert_eq!(address_path("tcp:host=x"), None);
    }

    /// Descriptors sent beside bytes are kept, in order, and close with their owner.
    #[test]
    fn descriptors_come_with_the_bytes() {
        let (a, b) = UnixStream::pair().unwrap();
        let mut bus = Bus { sock: a, serial: 0, rbuf: Vec::new(), inbox: VecDeque::new(), unique: String::new(), handler: None, fds: Some(VecDeque::new()), timeout: Duration::from_secs(1) };
        let (mut rd, wr) = std::io::pipe().unwrap();
        let mut ctl = [0u64; 8];
        let mut byte = *b"x";
        let mut iov = libc::iovec { iov_base: byte.as_mut_ptr().cast(), iov_len: 1 };
        // SAFETY: a well-formed message with one descriptor, on live buffers.
        unsafe {
            let mut m: libc::msghdr = std::mem::zeroed();
            m.msg_iov = &mut iov;
            m.msg_iovlen = 1;
            m.msg_control = ctl.as_mut_ptr().cast();
            m.msg_controllen = libc::CMSG_SPACE(4) as _;
            let c = libc::CMSG_FIRSTHDR(&m);
            (*c).cmsg_level = libc::SOL_SOCKET;
            (*c).cmsg_type = libc::SCM_RIGHTS;
            (*c).cmsg_len = libc::CMSG_LEN(4) as _;
            libc::CMSG_DATA(c).cast::<libc::c_int>().write_unaligned(wr.as_raw_fd());
            assert_eq!(libc::sendmsg(b.as_raw_fd(), &m, 0), 1);
        }
        drop(wr);
        let mut buf = [0u8; 16];
        assert_eq!(bus.receive(&mut buf).unwrap(), 1);
        let got = bus.fds.as_mut().unwrap().pop_front().unwrap();
        std::fs::File::from(got).write_all(b"through").unwrap();
        let mut s = String::new();
        rd.read_to_string(&mut s).unwrap();
        assert_eq!(s, "through");
    }

    /// Read-only: asks the real system bus for its id, when there is one.
    #[test]
    fn system_bus_answers() {
        let Ok(mut bus) = Bus::system() else { return };
        assert!(bus.unique.starts_with(':'));
        let id = bus.call("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "GetId", vec![]).unwrap();
        assert_eq!(id[0].as_str().map(str::len), Some(32));
        assert!(bus.has_owner("org.freedesktop.DBus"));
    }
}
