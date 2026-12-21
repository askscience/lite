//! An in-process fake IMAP and SMTP server for tests, benchmarks and
//! screenshots (feature `fake-server`; never in a packaged build).
//!
//! Both servers listen on 127.0.0.1 over plain TCP (the account's security
//! is "none"), one thread per connection, with every mailbox in memory
//! behind one mutex. The IMAP side speaks the subset of IMAP4rev1 the
//! io-email / io-imap client sends, plus IDLE, MOVE, UIDPLUS, CONDSTORE and
//! SPECIAL-USE, each of which can be switched off in [`Config`] so the
//! client's fallback paths (STATUS polling, COPY + EXPUNGE, the Message-ID
//! search after APPEND, no modseq) can be exercised. Every connection keeps
//! its own view of the selected mailbox (sequence numbers, known modseqs),
//! so changes made through [`FakeServer::add_message`] and friends, or by
//! another connection, reach it as untagged EXISTS / EXPUNGE / FETCH, also
//! while it idles. The SMTP side records what it is given ([`SentMail`])
//! and delivers nothing.
//!
//! The `synth_*` helpers build small synthetic RFC 5322 messages (plain,
//! HTML with a remote image, with an attachment, replies in a thread) with
//! distinct, increasing dates.

use std::io::{self, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use crate::mail::Account;

/// Read timeout outside IDLE: how often a connection looks at the stop flag.
const READ_TICK: Duration = Duration::from_millis(250);
/// Read timeout while idling: how fast a change reaches an idling client.
const IDLE_TICK: Duration = Duration::from_millis(50);
/// Largest literal (APPEND) or SMTP message accepted.
const MAX_LITERAL: usize = 64 * 1024 * 1024;
/// The hierarchy delimiter of every mailbox name.
const DELIMITER: char = '/';

/// What the fake server accepts and advertises.
#[derive(Debug, Clone)]
pub struct Config {
    pub user: String,
    pub password: String,
    /// IMAP port to bind on 127.0.0.1 (0: any free port).
    pub imap_port: u16,
    /// SMTP port to bind on 127.0.0.1 (0: any free port).
    pub smtp_port: u16,
    /// RFC 2177 IDLE.
    pub idle: bool,
    /// RFC 6851 MOVE.
    pub move_command: bool,
    /// RFC 4315 UIDPLUS (APPENDUID, COPYUID, UID EXPUNGE).
    pub uidplus: bool,
    /// RFC 7162 CONDSTORE (MODSEQ, CHANGEDSINCE, HIGHESTMODSEQ).
    pub condstore: bool,
    /// RFC 6154 SPECIAL-USE attributes on LIST.
    pub special_use: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            user: "sam@example.com".into(),
            password: "test".into(),
            imap_port: 0,
            smtp_port: 0,
            idle: true,
            move_command: true,
            uidplus: true,
            condstore: true,
            special_use: true,
        }
    }
}

/// One message the SMTP side accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentMail {
    /// The MAIL FROM address (no angle brackets).
    pub from: String,
    /// Every RCPT TO address, in order (no angle brackets).
    pub rcpt: Vec<String>,
    /// The DATA, dot-unstuffed, lines ending in CRLF.
    pub data: Vec<u8>,
}

struct Msg {
    uid: u32,
    flags: Vec<String>,
    raw: Arc<Vec<u8>>,
    modseq: u64,
    internal_date: String,
}

impl Msg {
    fn has(&self, flag: &str) -> bool {
        self.flags.iter().any(|f| f.eq_ignore_ascii_case(flag))
    }
}

struct Folder {
    name: String,
    special: String,
    uidvalidity: u32,
    uidnext: u32,
    highestmodseq: u64,
    /// Ascending UIDs.
    msgs: Vec<Msg>,
}

impl Folder {
    fn new(name: &str, special: &str, uidvalidity: u32) -> Self {
        Folder { name: name.into(), special: special.into(), uidvalidity, uidnext: 1, highestmodseq: 1, msgs: Vec::new() }
    }

    fn bump(&mut self) -> u64 {
        self.highestmodseq += 1;
        self.highestmodseq
    }

    fn pos(&self, uid: u32) -> Option<usize> {
        self.msgs.binary_search_by_key(&uid, |m| m.uid).ok()
    }

    fn get(&self, uid: u32) -> Option<&Msg> {
        self.pos(uid).map(|i| &self.msgs[i])
    }

    fn add(&mut self, raw: Arc<Vec<u8>>, flags: &[String], internal_date: Option<String>) -> u32 {
        let uid = self.uidnext;
        self.uidnext += 1;
        let modseq = self.bump();
        let mut fl: Vec<String> = Vec::new();
        for f in flags {
            push_flag(&mut fl, f);
        }
        self.msgs.push(Msg {
            uid,
            flags: fl,
            raw,
            modseq,
            internal_date: internal_date.unwrap_or_else(now_internal_date),
        });
        uid
    }

    fn unseen(&self) -> u32 {
        self.msgs.iter().filter(|m| !m.has("\\Seen")).count() as u32
    }

    fn max_uid(&self) -> u32 {
        self.msgs.last().map(|m| m.uid).unwrap_or(0)
    }
}

struct State {
    folders: Vec<Folder>,
    sent: Vec<SentMail>,
    commands: Vec<String>,
    logins: usize,
    next_uidvalidity: u32,
}

impl State {
    fn folder(&self, name: &str) -> Option<&Folder> {
        let name = canon_mailbox(name);
        self.folders.iter().find(|f| f.name == name)
    }

    fn folder_mut(&mut self, name: &str) -> Option<&mut Folder> {
        let name = canon_mailbox(name);
        self.folders.iter_mut().find(|f| f.name == name)
    }

    fn create(&mut self, name: &str, special: &str) -> &mut Folder {
        let name = canon_mailbox(name);
        if let Some(i) = self.folders.iter().position(|f| f.name == name) {
            return &mut self.folders[i];
        }
        let v = self.next_uidvalidity;
        self.next_uidvalidity += 1;
        self.folders.push(Folder::new(&name, special, v));
        self.folders.last_mut().expect("just pushed")
    }
}

struct Shared {
    cfg: Config,
    state: Mutex<State>,
    /// Raised on every change, so idling connections look for news.
    generation: AtomicU64,
    stop: AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn changed(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
    }

    fn capabilities(&self) -> String {
        let c = &self.cfg;
        let mut caps = vec!["IMAP4rev1", "SASL-IR", "AUTH=PLAIN", "ID", "ENABLE", "UNSELECT"];
        for (on, cap) in [
            (c.idle, "IDLE"),
            (c.move_command, "MOVE"),
            (c.uidplus, "UIDPLUS"),
            (c.condstore, "CONDSTORE"),
            (c.special_use, "SPECIAL-USE"),
        ] {
            if on {
                caps.push(cap);
            }
        }
        caps.join(" ")
    }

    fn check_login(&self, user: &str, password: &str) -> bool {
        user == self.cfg.user && password == self.cfg.password
    }
}

/// A running fake IMAP + SMTP server. Dropping it stops both listeners and,
/// within a quarter of a second, every open connection.
pub struct FakeServer {
    shared: Arc<Shared>,
    imap_addr: SocketAddr,
    smtp_addr: SocketAddr,
}

impl FakeServer {
    /// Bind both servers on 127.0.0.1 and start serving. The default
    /// mailboxes are INBOX, Sent, Drafts, Trash, Archive and Junk, all empty.
    /// Panics when a port cannot be bound (this is test tooling).
    pub fn start(cfg: Config) -> FakeServer {
        let imap = TcpListener::bind(("127.0.0.1", cfg.imap_port)).expect("bind the fake IMAP port");
        let smtp = TcpListener::bind(("127.0.0.1", cfg.smtp_port)).expect("bind the fake SMTP port");
        let imap_addr = imap.local_addr().expect("IMAP address");
        let smtp_addr = smtp.local_addr().expect("SMTP address");
        let mut state = State { folders: Vec::new(), sent: Vec::new(), commands: Vec::new(), logins: 0, next_uidvalidity: 1001 };
        for (name, special) in [
            ("INBOX", ""),
            ("Sent", "\\Sent"),
            ("Drafts", "\\Drafts"),
            ("Trash", "\\Trash"),
            ("Archive", "\\Archive"),
            ("Junk", "\\Junk"),
        ] {
            state.create(name, special);
        }
        let shared = Arc::new(Shared {
            cfg,
            state: Mutex::new(state),
            generation: AtomicU64::new(0),
            stop: AtomicBool::new(false),
        });
        accept_loop(imap, shared.clone(), "fake-imap", imap_session);
        accept_loop(smtp, shared.clone(), "fake-smtp", smtp_session);
        FakeServer { shared, imap_addr, smtp_addr }
    }

    pub fn imap_port(&self) -> u16 {
        self.imap_addr.port()
    }

    pub fn smtp_port(&self) -> u16 {
        self.smtp_addr.port()
    }

    /// A verified account pointing at this server (plain TCP, the configured
    /// credentials).
    pub fn account(&self) -> Account {
        let cfg = &self.shared.cfg;
        Account {
            id: "fake-account".into(),
            label: "Work".into(),
            email: cfg.user.clone(),
            provider: "custom".into(),
            imap_host: "127.0.0.1".into(),
            imap_port: self.imap_port(),
            imap_security: "none".into(),
            smtp_host: "127.0.0.1".into(),
            smtp_port: self.smtp_port(),
            smtp_security: "none".into(),
            username: cfg.user.clone(),
            password: cfg.password.clone(),
            verified: true,
            verified_at: None,
            last_error: None,
        }
    }

    /// Store a message in `folder` (created when missing) and return its UID.
    /// Connections that have the folder selected hear `* n EXISTS`.
    pub fn add_message(&self, folder: &str, raw: Vec<u8>, flags: &[&str]) -> u32 {
        let flags: Vec<String> = flags.iter().map(|f| f.to_string()).collect();
        let uid = self.shared.lock().create(folder, "").add(Arc::new(raw), &flags, None);
        self.shared.changed();
        uid
    }

    /// Replace the flags of one message (a no-op when it does not exist).
    pub fn set_flags(&self, folder: &str, uid: u32, flags: &[&str]) {
        let mut st = self.shared.lock();
        let Some(f) = st.folder_mut(folder) else { return };
        let Some(i) = f.pos(uid) else { return };
        let modseq = f.bump();
        let m = &mut f.msgs[i];
        m.flags.clear();
        for fl in flags {
            push_flag(&mut m.flags, fl);
        }
        m.modseq = modseq;
        drop(st);
        self.shared.changed();
    }

    /// Remove one message, as another client's EXPUNGE would.
    pub fn expunge(&self, folder: &str, uid: u32) {
        let mut st = self.shared.lock();
        let Some(f) = st.folder_mut(folder) else { return };
        if let Some(i) = f.pos(uid) {
            f.msgs.remove(i);
            f.bump();
        }
        drop(st);
        self.shared.changed();
    }

    /// Create a mailbox (no-op when it exists).
    pub fn create_folder(&self, name: &str) {
        self.shared.lock().create(name, "");
        self.shared.changed();
    }

    /// `(uid, flags, raw)` of every message in `folder`, by ascending UID.
    pub fn messages(&self, folder: &str) -> Vec<(u32, Vec<String>, Vec<u8>)> {
        let st = self.shared.lock();
        st.folder(folder)
            .map(|f| f.msgs.iter().map(|m| (m.uid, m.flags.clone(), m.raw.as_ref().clone())).collect())
            .unwrap_or_default()
    }

    /// Every mailbox name, in creation order.
    pub fn folders(&self) -> Vec<String> {
        self.shared.lock().folders.iter().map(|f| f.name.clone()).collect()
    }

    /// UIDVALIDITY of `folder` (0 when it does not exist).
    pub fn uidvalidity(&self, folder: &str) -> u32 {
        self.shared.lock().folder(folder).map(|f| f.uidvalidity).unwrap_or(0)
    }

    /// Everything the SMTP side accepted, in order.
    pub fn sent(&self) -> Vec<SentMail> {
        self.shared.lock().sent.clone()
    }

    /// The IMAP commands received, without tags, literals shown as `{n}`
    /// and credentials redacted.
    pub fn commands(&self) -> Vec<String> {
        self.shared.lock().commands.clone()
    }

    /// Forget the command log.
    pub fn clear_commands(&self) {
        self.shared.lock().commands.clear();
    }

    /// Successful IMAP logins so far.
    pub fn logins(&self) -> usize {
        self.shared.lock().logins
    }

    /// Give `folder` a new UIDVALIDITY and renumber its messages from 1, as a
    /// server rebuilding its index would. Connections that have it selected
    /// get `* BYE` at their next command.
    pub fn reset_uidvalidity(&self, folder: &str) {
        let mut st = self.shared.lock();
        let v = st.next_uidvalidity;
        let Some(f) = st.folder_mut(folder) else { return };
        f.uidvalidity = v;
        for (i, m) in f.msgs.iter_mut().enumerate() {
            m.uid = i as u32 + 1;
        }
        f.uidnext = f.msgs.len() as u32 + 1;
        f.bump();
        st.next_uidvalidity += 1;
        drop(st);
        self.shared.changed();
    }
}

impl Drop for FakeServer {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        // Wake both accept loops so they see the flag.
        let _ = TcpStream::connect(self.imap_addr);
        let _ = TcpStream::connect(self.smtp_addr);
    }
}

fn accept_loop(listener: TcpListener, shared: Arc<Shared>, name: &str, serve: fn(Arc<Shared>, TcpStream)) {
    let thread_name = name.to_string();
    let _ = thread::Builder::new().name(thread_name.clone()).spawn(move || {
        for stream in listener.incoming() {
            if shared.stop.load(Ordering::SeqCst) {
                break;
            }
            let Ok(stream) = stream else { continue };
            let sh = shared.clone();
            let _ = thread::Builder::new().name(format!("{thread_name}-conn")).spawn(move || serve(sh, stream));
        }
    });
}

// ── line I/O ──────────────────────────────────────────────────

struct Wire {
    s: TcpStream,
    buf: Vec<u8>,
    shared: Arc<Shared>,
}

impl Wire {
    fn new(s: TcpStream, shared: Arc<Shared>) -> Self {
        let _ = s.set_nodelay(true);
        let _ = s.set_read_timeout(Some(READ_TICK));
        Wire { s, buf: Vec::new(), shared }
    }

    fn stopped(&self) -> io::Result<()> {
        if self.shared.stop.load(Ordering::SeqCst) {
            return Err(io::Error::new(ErrorKind::ConnectionAborted, "server stopped"));
        }
        Ok(())
    }

    /// Read what is available: false on a read timeout.
    fn fill(&mut self) -> io::Result<bool> {
        let mut tmp = [0u8; 16 * 1024];
        match self.s.read(&mut tmp) {
            Ok(0) => Err(io::Error::new(ErrorKind::UnexpectedEof, "peer closed")),
            Ok(n) => {
                self.buf.extend_from_slice(&tmp[..n]);
                Ok(true)
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// A buffered line without its CRLF (or bare LF), if one is complete.
    fn take_line(&mut self) -> Option<Vec<u8>> {
        let nl = self.buf.iter().position(|b| *b == b'\n')?;
        let mut line: Vec<u8> = self.buf.drain(..=nl).collect();
        line.pop();
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        Some(line)
    }

    fn read_line(&mut self) -> io::Result<Vec<u8>> {
        loop {
            if let Some(line) = self.take_line() {
                return Ok(line);
            }
            self.stopped()?;
            if self.buf.len() > MAX_LITERAL {
                return Err(io::Error::new(ErrorKind::InvalidData, "line too long"));
            }
            self.fill()?;
        }
    }

    fn read_exact(&mut self, n: usize) -> io::Result<Vec<u8>> {
        while self.buf.len() < n {
            self.stopped()?;
            self.fill()?;
        }
        Ok(self.buf.drain(..n).collect())
    }

    fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.s.write_all(bytes)
    }

    fn send_str(&mut self, s: &str) -> io::Result<()> {
        self.s.write_all(s.as_bytes())
    }
}

// ── IMAP tokens ───────────────────────────────────────────────

#[derive(Debug, Clone)]
enum Tok {
    Atom(String),
    /// A quoted string or a literal.
    Str(Vec<u8>),
    List(Vec<Tok>),
}

impl Tok {
    fn atom(&self) -> Option<&str> {
        match self {
            Tok::Atom(a) => Some(a),
            _ => None,
        }
    }

    /// An astring (atom, quoted or literal) as text.
    fn text(&self) -> Option<String> {
        match self {
            Tok::Atom(a) => Some(a.clone()),
            Tok::Str(s) => Some(String::from_utf8_lossy(s).into_owned()),
            Tok::List(_) => None,
        }
    }

    fn is(&self, word: &str) -> bool {
        self.atom().map(|a| a.eq_ignore_ascii_case(word)).unwrap_or(false)
    }
}

struct Tokenizer<'a> {
    b: &'a [u8],
    i: usize,
}

impl Tokenizer<'_> {
    fn items(&mut self, close: Option<u8>) -> Result<Vec<Tok>, String> {
        let mut out = Vec::new();
        loop {
            while self.i < self.b.len() && self.b[self.i] == b' ' {
                self.i += 1;
            }
            if self.i >= self.b.len() {
                return match close {
                    Some(_) => Err("unclosed list".into()),
                    None => Ok(out),
                };
            }
            let c = self.b[self.i];
            if Some(c) == close {
                self.i += 1;
                return Ok(out);
            }
            match c {
                b'(' => {
                    self.i += 1;
                    out.push(Tok::List(self.items(Some(b')'))?));
                }
                b'"' => out.push(Tok::Str(self.quoted()?)),
                b'{' => out.push(Tok::Str(self.literal()?)),
                b'~' if self.b.get(self.i + 1) == Some(&b'{') => {
                    self.i += 1;
                    out.push(Tok::Str(self.literal()?));
                }
                b')' => return Err("unexpected )".into()),
                _ => out.push(Tok::Atom(self.atom())),
            }
        }
    }

    fn quoted(&mut self) -> Result<Vec<u8>, String> {
        self.i += 1;
        let mut out = Vec::new();
        while self.i < self.b.len() {
            let c = self.b[self.i];
            self.i += 1;
            match c {
                b'"' => return Ok(out),
                b'\\' if self.i < self.b.len() => {
                    out.push(self.b[self.i]);
                    self.i += 1;
                }
                _ => out.push(c),
            }
        }
        Err("unterminated quoted string".into())
    }

    fn literal(&mut self) -> Result<Vec<u8>, String> {
        let close = self.b[self.i..].iter().position(|c| *c == b'}').ok_or("bad literal")? + self.i;
        let spec = std::str::from_utf8(&self.b[self.i + 1..close]).map_err(|_| "bad literal")?;
        let n: usize = spec.trim_end_matches('+').parse().map_err(|_| "bad literal size")?;
        let mut start = close + 1;
        if self.b.get(start) == Some(&b'\r') {
            start += 1;
        }
        if self.b.get(start) == Some(&b'\n') {
            start += 1;
        }
        if start + n > self.b.len() {
            return Err("short literal".into());
        }
        self.i = start + n;
        Ok(self.b[start..start + n].to_vec())
    }

    /// An atom; `[...]` sections may hold spaces and parentheses.
    fn atom(&mut self) -> String {
        let start = self.i;
        let mut depth = 0usize;
        while self.i < self.b.len() {
            let c = self.b[self.i];
            match c {
                b'[' => depth += 1,
                b']' => depth = depth.saturating_sub(1),
                b' ' | b'(' | b')' | b'\r' | b'\n' if depth == 0 => break,
                _ => {}
            }
            self.i += 1;
        }
        String::from_utf8_lossy(&self.b[start..self.i]).into_owned()
    }
}

fn tokenize(b: &[u8]) -> Result<Vec<Tok>, String> {
    Tokenizer { b, i: 0 }.items(None)
}

/// `{n}` / `{n+}` at the end of a command line: (size, synchronizing).
fn literal_suffix(line: &[u8]) -> Option<(usize, bool)> {
    if line.last() != Some(&b'}') {
        return None;
    }
    let open = line.iter().rposition(|c| *c == b'{')?;
    let inner = std::str::from_utf8(&line[open + 1..line.len() - 1]).ok()?;
    let (digits, sync) = match inner.strip_suffix('+') {
        Some(d) => (d, false),
        None => (inner, true),
    };
    digits.parse().ok().map(|n| (n, sync))
}

// ── formatting helpers ────────────────────────────────────────

fn canon_mailbox(name: &str) -> String {
    let name = name.trim_end_matches(DELIMITER);
    if name.eq_ignore_ascii_case("INBOX") {
        "INBOX".into()
    } else {
        name.to_string()
    }
}

fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// System flags in their canonical spelling; keywords as given.
fn canon_flag(f: &str) -> Option<String> {
    const SYSTEM: [&str; 5] = ["\\Seen", "\\Answered", "\\Flagged", "\\Deleted", "\\Draft"];
    if f.eq_ignore_ascii_case("\\Recent") || f.is_empty() {
        return None;
    }
    Some(SYSTEM.iter().find(|s| s.eq_ignore_ascii_case(f)).map(|s| s.to_string()).unwrap_or_else(|| f.to_string()))
}

fn push_flag(flags: &mut Vec<String>, f: &str) {
    if let Some(f) = canon_flag(f) {
        if !flags.iter().any(|x| x.eq_ignore_ascii_case(&f)) {
            flags.push(f);
        }
    }
}

fn flag_list(flags: &[String]) -> String {
    format!("({})", flags.join(" "))
}

fn now_internal_date() -> String {
    chrono::Utc::now().format("%d-%b-%Y %H:%M:%S +0000").to_string()
}

/// `1,4,9:12` (ascending, ranges collapsed).
fn uid_set_string(uids: &[u32]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < uids.len() {
        let start = uids[i];
        let mut end = start;
        while i + 1 < uids.len() && uids[i + 1] == end + 1 {
            i += 1;
            end = uids[i];
        }
        out.push(if start == end { start.to_string() } else { format!("{start}:{end}") });
        i += 1;
    }
    out.join(",")
}

/// A sequence or UID set as inclusive ranges; `*` is `max`.
fn parse_set(s: &str, max: u32) -> Option<Vec<(u32, u32)>> {
    let num = |p: &str| -> Option<u32> {
        if p == "*" {
            Some(max)
        } else {
            p.parse::<u32>().ok().filter(|n| *n > 0)
        }
    };
    let mut out = Vec::new();
    for part in s.split(',') {
        let (a, b) = match part.split_once(':') {
            Some((a, b)) => (num(a)?, num(b)?),
            None => {
                let n = num(part)?;
                (n, n)
            }
        };
        out.push((a.min(b), a.max(b)));
    }
    Some(out)
}

fn in_set(set: &[(u32, u32)], n: u32) -> bool {
    set.iter().any(|(a, b)| *a <= n && n <= *b)
}

fn find_bytes(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn contains_ci(hay: &[u8], needle: &str) -> bool {
    let needle = needle.as_bytes().to_ascii_lowercase();
    if needle.is_empty() {
        return true;
    }
    hay.windows(needle.len()).any(|w| w.eq_ignore_ascii_case(&needle))
}

/// (header block including the blank line, body).
fn split_message(raw: &[u8]) -> (&[u8], &[u8]) {
    if let Some(p) = find_bytes(raw, b"\r\n\r\n") {
        (&raw[..p + 4], &raw[p + 4..])
    } else if let Some(p) = find_bytes(raw, b"\n\n") {
        (&raw[..p + 2], &raw[p + 2..])
    } else {
        (raw, &[])
    }
}

/// Header fields: (name, raw lines including folding and line ends).
fn header_fields(header: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut out: Vec<(String, Vec<u8>)> = Vec::new();
    for line in header.split_inclusive(|b| *b == b'\n') {
        let trimmed = line.strip_suffix(b"\n").unwrap_or(line);
        let trimmed = trimmed.strip_suffix(b"\r").unwrap_or(trimmed);
        if trimmed.is_empty() {
            break;
        }
        if matches!(line[0], b' ' | b'\t') {
            if let Some(last) = out.last_mut() {
                last.1.extend_from_slice(line);
            }
            continue;
        }
        let name = trimmed.iter().position(|b| *b == b':').map(|p| &trimmed[..p]).unwrap_or(trimmed);
        out.push((String::from_utf8_lossy(name).trim().to_string(), line.to_vec()));
    }
    out
}

/// The unfolded value of every `name` field.
fn header_values(raw: &[u8], name: &str) -> Vec<String> {
    let (header, _) = split_message(raw);
    header_fields(header)
        .into_iter()
        .filter(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, line)| {
            let text = String::from_utf8_lossy(&line).into_owned();
            let value = text.split_once(':').map(|(_, v)| v).unwrap_or("");
            value.split_whitespace().collect::<Vec<_>>().join(" ")
        })
        .collect()
}

/// The bytes of a BODY[section] (`spec` upper-cased by the caller).
fn section_bytes(raw: &[u8], spec: &str) -> Vec<u8> {
    let (header, body) = split_message(raw);
    match spec {
        "" => raw.to_vec(),
        "HEADER" => header.to_vec(),
        "TEXT" => body.to_vec(),
        _ if spec.starts_with("HEADER.FIELDS") => {
            let not = spec.starts_with("HEADER.FIELDS.NOT");
            let names: Vec<String> = spec
                .split_once('(')
                .map(|(_, rest)| rest.trim_end_matches(')').split_whitespace().map(|s| s.trim_matches('"').to_string()).collect())
                .unwrap_or_default();
            let mut out = Vec::new();
            for (name, line) in header_fields(header) {
                if names.iter().any(|n| n.eq_ignore_ascii_case(&name)) != not {
                    out.extend_from_slice(&line);
                }
            }
            out.extend_from_slice(b"\r\n");
            out
        }
        // Body parts by number are not modelled.
        _ => Vec::new(),
    }
}

// ── IMAP session ──────────────────────────────────────────────

/// A connection's view of its selected mailbox: sequence numbers and the
/// modseq each message had when this client last heard of it.
struct View {
    folder: String,
    uidvalidity: u32,
    read_only: bool,
    uids: Vec<(u32, u64)>,
}

impl View {
    fn max_uid(&self) -> u32 {
        self.uids.last().map(|u| u.0).unwrap_or(0)
    }
}

/// Untagged EXPUNGE / EXISTS (and FETCH for flag changes when `flags`)
/// bringing `view` up to date. None: the mailbox is gone or its
/// UIDVALIDITY changed, and the connection must end.
fn sync_view(st: &State, view: &mut View, flags: bool, modseq: bool) -> Option<Vec<u8>> {
    let f = st.folder(&view.folder)?;
    if f.uidvalidity != view.uidvalidity {
        return None;
    }
    let mut out = String::new();
    // Highest sequence number first, so the lower ones stay valid.
    let mut i = view.uids.len();
    while i > 0 {
        i -= 1;
        if f.pos(view.uids[i].0).is_none() {
            view.uids.remove(i);
            out.push_str(&format!("* {} EXPUNGE\r\n", i + 1));
        }
    }
    let max = view.max_uid();
    let before = view.uids.len();
    for m in f.msgs.iter().filter(|m| m.uid > max) {
        view.uids.push((m.uid, m.modseq));
    }
    if view.uids.len() != before {
        out.push_str(&format!("* {} EXISTS\r\n", view.uids.len()));
    }
    if flags {
        for (i, (uid, known)) in view.uids.iter_mut().enumerate() {
            if let Some(m) = f.get(*uid) {
                if m.modseq > *known {
                    *known = m.modseq;
                    let ms = if modseq { format!(" MODSEQ ({})", m.modseq) } else { String::new() };
                    out.push_str(&format!("* {} FETCH (UID {} FLAGS {}{ms})\r\n", i + 1, uid, flag_list(&m.flags)));
                }
            }
        }
    }
    Some(out.into_bytes())
}

/// What a command handler wants next.
enum Next {
    Continue,
    Close,
}

type Res = io::Result<Next>;

struct Imap {
    wire: Wire,
    shared: Arc<Shared>,
    user: Option<String>,
    selected: Option<View>,
    /// CONDSTORE enabled on this connection (MODSEQ in every FETCH).
    condstore: bool,
}

fn imap_session(shared: Arc<Shared>, stream: TcpStream) {
    let mut s = Imap { wire: Wire::new(stream, shared.clone()), shared, user: None, selected: None, condstore: false };
    let greeting = format!("* OK [CAPABILITY {}] Lite fake IMAP ready\r\n", s.shared.capabilities());
    if s.wire.send_str(&greeting).is_err() {
        return;
    }
    loop {
        let (cmd, log) = match s.read_command() {
            Ok(c) => c,
            Err(_) => return,
        };
        match s.dispatch(&cmd, log) {
            Ok(Next::Continue) => {}
            Ok(Next::Close) | Err(_) => return,
        }
    }
}

impl Imap {
    /// One command with its literals inline, plus its log line (literals
    /// shown as `{n}`).
    fn read_command(&mut self) -> io::Result<(Vec<u8>, String)> {
        let mut cmd = Vec::new();
        let mut log = String::new();
        loop {
            let line = self.wire.read_line()?;
            log.push_str(&String::from_utf8_lossy(&line));
            cmd.extend_from_slice(&line);
            let Some((n, sync)) = literal_suffix(&line) else {
                return Ok((cmd, log));
            };
            if n > MAX_LITERAL {
                return Err(io::Error::new(ErrorKind::InvalidData, "literal too large"));
            }
            if sync {
                self.wire.send(b"+ Ready for literal data\r\n")?;
            }
            cmd.extend_from_slice(b"\r\n");
            cmd.extend(self.wire.read_exact(n)?);
        }
    }

    fn log(&self, line: String) {
        self.shared.lock().commands.push(line);
    }

    fn ok(&mut self, tag: &str, text: &str) -> Res {
        self.wire.send_str(&format!("{tag} OK {text}\r\n"))?;
        Ok(Next::Continue)
    }

    fn no(&mut self, tag: &str, text: &str) -> Res {
        self.wire.send_str(&format!("{tag} NO {text}\r\n"))?;
        Ok(Next::Continue)
    }

    fn bad(&mut self, tag: &str, text: &str) -> Res {
        self.wire.send_str(&format!("{tag} BAD {text}\r\n"))?;
        Ok(Next::Continue)
    }

    /// Send what changed in the selected mailbox; a vanished mailbox or a new
    /// UIDVALIDITY ends the connection with BYE.
    fn sync(&mut self, flags: bool) -> io::Result<()> {
        let shared = self.shared.clone();
        let modseq = self.condstore;
        let out = {
            let st = shared.lock();
            match self.selected.as_mut() {
                None => return Ok(()),
                Some(view) => sync_view(&st, view, flags, modseq),
            }
        };
        match out {
            Some(bytes) => {
                if !bytes.is_empty() {
                    self.wire.send(&bytes)?;
                }
                Ok(())
            }
            None => {
                self.wire.send(b"* BYE Mailbox UIDVALIDITY changed or mailbox deleted\r\n")?;
                Err(io::Error::new(ErrorKind::ConnectionAborted, "mailbox state lost"))
            }
        }
    }

    fn dispatch(&mut self, cmd: &[u8], log: String) -> Res {
        // The log line without the tag.
        let untagged = log.split_once(' ').map(|(_, r)| r.to_string()).unwrap_or_default();
        let toks = match tokenize(cmd) {
            Ok(t) => t,
            Err(e) => {
                let tag = String::from_utf8_lossy(cmd).split(' ').next().unwrap_or("*").to_string();
                self.log(untagged);
                return self.bad(&tag, &format!("Parse error: {e}"));
            }
        };
        let Some(tag) = toks.first().and_then(Tok::atom).map(str::to_string) else {
            return self.bad("*", "Missing tag");
        };
        let Some(name) = toks.get(1).and_then(Tok::atom).map(str::to_ascii_uppercase) else {
            self.log(untagged);
            return self.bad(&tag, "Missing command");
        };
        let mut args = &toks[2..];
        let mut uid = false;
        let mut command = name.clone();
        if name == "UID" {
            uid = true;
            command = args.first().and_then(Tok::atom).map(str::to_ascii_uppercase).unwrap_or_default();
            args = args.get(1..).unwrap_or(&[]);
        }
        self.log(match command.as_str() {
            "LOGIN" => format!("LOGIN {} [redacted]", args.first().and_then(Tok::text).unwrap_or_default()),
            "AUTHENTICATE" => format!("AUTHENTICATE {} [redacted]", args.first().and_then(Tok::text).unwrap_or_default()),
            _ => untagged,
        });

        let authed = self.user.is_some();
        match (command.as_str(), uid) {
            ("CAPABILITY", false) => {
                let caps = self.shared.capabilities();
                self.wire.send_str(&format!("* CAPABILITY {caps}\r\n"))?;
                self.ok(&tag, "CAPABILITY completed")
            }
            ("NOOP", false) | ("CHECK", false) => {
                self.sync(true)?;
                self.ok(&tag, &format!("{command} completed"))
            }
            ("LOGOUT", false) => {
                self.wire.send_str("* BYE Logging out\r\n")?;
                self.ok(&tag, "LOGOUT completed")?;
                Ok(Next::Close)
            }
            ("ID", false) => {
                self.wire.send_str("* ID (\"name\" \"lite-fake-imap\" \"version\" \"1\")\r\n")?;
                self.ok(&tag, "ID completed")
            }
            ("STARTTLS", false) => self.bad(&tag, "TLS is not available on the fake server"),
            ("LOGIN", false) => self.cmd_login(&tag, args),
            ("AUTHENTICATE", false) => self.cmd_authenticate(&tag, args),
            _ if !authed => self.bad(&tag, "Not authenticated"),
            ("ENABLE", false) => self.cmd_enable(&tag, args),
            ("LIST", false) | ("LSUB", false) => self.cmd_list(&tag, args, &command),
            ("STATUS", false) => self.cmd_status(&tag, args),
            ("SELECT", false) => self.cmd_select(&tag, args, false),
            ("EXAMINE", false) => self.cmd_select(&tag, args, true),
            ("CREATE", false) => self.cmd_create(&tag, args),
            ("DELETE", false) => self.cmd_delete(&tag, args),
            ("RENAME", false) => self.cmd_rename(&tag, args),
            ("SUBSCRIBE", false) | ("UNSUBSCRIBE", false) => self.ok(&tag, &format!("{command} completed")),
            ("APPEND", false) => self.cmd_append(&tag, args),
            ("IDLE", false) => self.cmd_idle(&tag),
            _ if self.selected.is_none() => self.bad(&tag, "No mailbox selected"),
            ("CLOSE", false) => self.cmd_close(&tag, true),
            ("UNSELECT", false) => self.cmd_close(&tag, false),
            ("EXPUNGE", u) => self.cmd_expunge(&tag, args, u),
            ("FETCH", u) => self.cmd_fetch(&tag, args, u),
            ("STORE", u) => self.cmd_store(&tag, args, u),
            ("SEARCH", u) => self.cmd_search(&tag, args, u),
            ("COPY", u) => self.cmd_copy(&tag, args, u, false),
            ("MOVE", u) => {
                if !self.shared.cfg.move_command {
                    return self.bad(&tag, "MOVE is not supported");
                }
                self.cmd_copy(&tag, args, u, true)
            }
            _ => self.bad(&tag, &format!("Unknown command {name}")),
        }
    }

    fn logged_in(&mut self, tag: &str, user: String, verb: &str) -> Res {
        self.user = Some(user);
        self.shared.lock().logins += 1;
        let caps = self.shared.capabilities();
        self.ok(tag, &format!("[CAPABILITY {caps}] {verb} completed"))
    }

    fn cmd_login(&mut self, tag: &str, args: &[Tok]) -> Res {
        let (Some(user), Some(pass)) = (args.first().and_then(Tok::text), args.get(1).and_then(Tok::text)) else {
            return self.bad(tag, "LOGIN needs a user and a password");
        };
        if !self.shared.check_login(&user, &pass) {
            return self.no(tag, "[AUTHENTICATIONFAILED] Invalid credentials");
        }
        self.logged_in(tag, user, "LOGIN")
    }

    fn cmd_authenticate(&mut self, tag: &str, args: &[Tok]) -> Res {
        if !args.first().map(|t| t.is("PLAIN")).unwrap_or(false) {
            return self.no(tag, "Unsupported authentication mechanism");
        }
        let response = match args.get(1).and_then(Tok::text) {
            Some(ir) => ir,
            None => {
                self.wire.send(b"+ \r\n")?;
                String::from_utf8_lossy(&self.wire.read_line()?).into_owned()
            }
        };
        if response.trim() == "*" {
            return self.bad(tag, "AUTHENTICATE cancelled");
        }
        let decoded = if response.trim() == "=" { Some(Vec::new()) } else { b64_decode(response.trim()) };
        let Some(decoded) = decoded else {
            return self.bad(tag, "Invalid base64");
        };
        let parts: Vec<&[u8]> = decoded.split(|b| *b == 0).collect();
        if parts.len() != 3 {
            return self.no(tag, "[AUTHENTICATIONFAILED] Invalid credentials");
        }
        let user = String::from_utf8_lossy(parts[1]).into_owned();
        let pass = String::from_utf8_lossy(parts[2]).into_owned();
        if !self.shared.check_login(&user, &pass) {
            return self.no(tag, "[AUTHENTICATIONFAILED] Invalid credentials");
        }
        self.logged_in(tag, user, "AUTHENTICATE")
    }

    fn cmd_enable(&mut self, tag: &str, args: &[Tok]) -> Res {
        let mut enabled = Vec::new();
        for a in args {
            if a.is("CONDSTORE") && self.shared.cfg.condstore {
                self.condstore = true;
                enabled.push("CONDSTORE");
            }
        }
        if !enabled.is_empty() {
            self.wire.send_str(&format!("* ENABLED {}\r\n", enabled.join(" ")))?;
        }
        self.ok(tag, "ENABLE completed")
    }

    fn cmd_list(&mut self, tag: &str, args: &[Tok], verb: &str) -> Res {
        let mut args = args;
        // LIST-EXTENDED selection options: `LIST (SPECIAL-USE) "" "*"`.
        let mut only_special = false;
        if let Some(Tok::List(opts)) = args.first() {
            only_special = opts.iter().any(|o| o.is("SPECIAL-USE"));
            args = &args[1..];
        }
        let (Some(reference), Some(pattern)) = (args.first().and_then(Tok::text), args.get(1).and_then(Tok::text)) else {
            return self.bad(tag, "LIST needs a reference and a pattern");
        };
        let mut out = String::new();
        if pattern.is_empty() {
            out.push_str(&format!("* {verb} (\\Noselect) \"{DELIMITER}\" \"\"\r\n"));
        } else {
            let full = format!("{reference}{pattern}");
            let st = self.shared.lock();
            for f in &st.folders {
                if !glob(full.as_bytes(), f.name.as_bytes()) && !(f.name == "INBOX" && full.eq_ignore_ascii_case("INBOX")) {
                    continue;
                }
                if only_special && f.special.is_empty() {
                    continue;
                }
                let prefix = format!("{}{DELIMITER}", f.name);
                let children = st.folders.iter().any(|o| o.name.starts_with(&prefix));
                let mut attrs = vec![if children { "\\HasChildren" } else { "\\HasNoChildren" }];
                if self.shared.cfg.special_use && !f.special.is_empty() {
                    attrs.push(&f.special);
                }
                out.push_str(&format!("* {verb} ({}) \"{DELIMITER}\" {}\r\n", attrs.join(" "), quote(&f.name)));
            }
        }
        self.wire.send_str(&out)?;
        self.sync(false)?;
        self.ok(tag, &format!("{verb} completed"))
    }

    fn cmd_status(&mut self, tag: &str, args: &[Tok]) -> Res {
        let (Some(name), Some(Tok::List(items))) = (args.first().and_then(Tok::text), args.get(1)) else {
            return self.bad(tag, "STATUS needs a mailbox and items");
        };
        let line = {
            let st = self.shared.lock();
            let Some(f) = st.folder(&name) else {
                drop(st);
                return self.no(tag, "[NONEXISTENT] No such mailbox");
            };
            let mut parts = Vec::new();
            for item in items {
                let item = item.atom().unwrap_or("").to_ascii_uppercase();
                let value = match item.as_str() {
                    "MESSAGES" => f.msgs.len() as u64,
                    "UNSEEN" => f.unseen() as u64,
                    "UIDNEXT" => f.uidnext as u64,
                    "UIDVALIDITY" => f.uidvalidity as u64,
                    "RECENT" => 0,
                    "HIGHESTMODSEQ" if self.shared.cfg.condstore => f.highestmodseq,
                    _ => {
                        drop(st);
                        return self.bad(tag, &format!("Unsupported STATUS item {item}"));
                    }
                };
                parts.push(format!("{item} {value}"));
            }
            format!("* STATUS {} ({})\r\n", quote(&f.name), parts.join(" "))
        };
        self.wire.send_str(&line)?;
        self.sync(false)?;
        self.ok(tag, "STATUS completed")
    }

    fn cmd_select(&mut self, tag: &str, args: &[Tok], read_only: bool) -> Res {
        self.selected = None;
        let Some(name) = args.first().and_then(Tok::text) else {
            return self.bad(tag, "SELECT needs a mailbox");
        };
        if let Some(Tok::List(params)) = args.get(1) {
            for p in params {
                if p.is("CONDSTORE") && self.shared.cfg.condstore {
                    self.condstore = true;
                } else {
                    return self.bad(tag, "Unsupported SELECT parameter");
                }
            }
        }
        let shared = self.shared.clone();
        let st = shared.lock();
        let Some(f) = st.folder(&name) else {
            drop(st);
            return self.no(tag, "[NONEXISTENT] No such mailbox");
        };
        let mut out = String::new();
        out.push_str("* FLAGS (\\Answered \\Flagged \\Deleted \\Seen \\Draft)\r\n");
        out.push_str("* OK [PERMANENTFLAGS (\\Answered \\Flagged \\Deleted \\Seen \\Draft \\*)] Flags permitted\r\n");
        out.push_str(&format!("* {} EXISTS\r\n* 0 RECENT\r\n", f.msgs.len()));
        if let Some(first) = f.msgs.iter().position(|m| !m.has("\\Seen")) {
            out.push_str(&format!("* OK [UNSEEN {}] First unseen\r\n", first + 1));
        }
        out.push_str(&format!("* OK [UIDVALIDITY {}] UIDs valid\r\n", f.uidvalidity));
        out.push_str(&format!("* OK [UIDNEXT {}] Predicted next UID\r\n", f.uidnext));
        if self.shared.cfg.condstore {
            out.push_str(&format!("* OK [HIGHESTMODSEQ {}] Highest\r\n", f.highestmodseq));
        }
        let mode = if read_only { "READ-ONLY" } else { "READ-WRITE" };
        out.push_str(&format!("{tag} OK [{mode}] {} completed\r\n", if read_only { "EXAMINE" } else { "SELECT" }));
        let view = View {
            folder: f.name.clone(),
            uidvalidity: f.uidvalidity,
            read_only,
            uids: f.msgs.iter().map(|m| (m.uid, m.modseq)).collect(),
        };
        drop(st);
        self.selected = Some(view);
        self.wire.send_str(&out)?;
        Ok(Next::Continue)
    }

    fn cmd_create(&mut self, tag: &str, args: &[Tok]) -> Res {
        let Some(name) = args.first().and_then(Tok::text).map(|n| canon_mailbox(&n)) else {
            return self.bad(tag, "CREATE needs a mailbox");
        };
        if name.is_empty() {
            return self.bad(tag, "Empty mailbox name");
        }
        {
            let mut st = self.shared.lock();
            if st.folder(&name).is_some() {
                drop(st);
                return self.no(tag, "[ALREADYEXISTS] Mailbox already exists");
            }
            st.create(&name, "");
        }
        self.shared.changed();
        self.ok(tag, "CREATE completed")
    }

    fn cmd_delete(&mut self, tag: &str, args: &[Tok]) -> Res {
        let Some(name) = args.first().and_then(Tok::text).map(|n| canon_mailbox(&n)) else {
            return self.bad(tag, "DELETE needs a mailbox");
        };
        if name == "INBOX" {
            return self.no(tag, "INBOX cannot be deleted");
        }
        let removed = {
            let mut st = self.shared.lock();
            let before = st.folders.len();
            st.folders.retain(|f| f.name != name);
            before != st.folders.len()
        };
        if !removed {
            return self.no(tag, "[NONEXISTENT] No such mailbox");
        }
        self.shared.changed();
        self.ok(tag, "DELETE completed")
    }

    fn cmd_rename(&mut self, tag: &str, args: &[Tok]) -> Res {
        let (Some(from), Some(to)) = (args.first().and_then(Tok::text), args.get(1).and_then(Tok::text)) else {
            return self.bad(tag, "RENAME needs two mailboxes");
        };
        let (from, to) = (canon_mailbox(&from), canon_mailbox(&to));
        {
            let mut st = self.shared.lock();
            if st.folder(&to).is_some() {
                drop(st);
                return self.no(tag, "[ALREADYEXISTS] Target exists");
            }
            let v = st.next_uidvalidity;
            let Some(f) = st.folder_mut(&from) else {
                drop(st);
                return self.no(tag, "[NONEXISTENT] No such mailbox");
            };
            f.name = to;
            f.uidvalidity = v;
            st.next_uidvalidity += 1;
        }
        self.shared.changed();
        self.ok(tag, "RENAME completed")
    }

    fn cmd_append(&mut self, tag: &str, args: &[Tok]) -> Res {
        let Some(name) = args.first().and_then(Tok::text) else {
            return self.bad(tag, "APPEND needs a mailbox");
        };
        let Some(Tok::Str(raw)) = args.last().filter(|_| args.len() >= 2) else {
            return self.bad(tag, "APPEND needs a message literal");
        };
        let mut flags = Vec::new();
        let mut date = None;
        for a in &args[1..args.len() - 1] {
            match a {
                Tok::List(l) => flags.extend(l.iter().filter_map(Tok::text)),
                Tok::Str(d) => date = Some(String::from_utf8_lossy(d).into_owned()),
                Tok::Atom(_) => return self.bad(tag, "Unexpected APPEND argument"),
            }
        }
        let appended = {
            let mut st = self.shared.lock();
            st.folder_mut(&name).map(|f| (f.uidvalidity, f.add(Arc::new(raw.clone()), &flags, date)))
        };
        let Some((validity, uid)) = appended else {
            return self.no(tag, "[TRYCREATE] No such mailbox");
        };
        self.shared.changed();
        self.sync(false)?;
        if self.shared.cfg.uidplus {
            self.ok(tag, &format!("[APPENDUID {validity} {uid}] APPEND completed"))
        } else {
            self.ok(tag, "APPEND completed")
        }
    }

    fn cmd_idle(&mut self, tag: &str) -> Res {
        if !self.shared.cfg.idle {
            return self.bad(tag, "IDLE is not supported");
        }
        self.wire.send(b"+ idling\r\n")?;
        let mut seen = self.shared.generation.load(Ordering::SeqCst);
        self.sync(true)?;
        let _ = self.wire.s.set_read_timeout(Some(IDLE_TICK));
        let result = loop {
            if let Some(line) = self.wire.take_line() {
                let text = String::from_utf8_lossy(&line).into_owned();
                self.log(text.clone());
                break Ok(text.trim().eq_ignore_ascii_case("DONE"));
            }
            if let Err(e) = self.wire.stopped() {
                break Err(e);
            }
            let now = self.shared.generation.load(Ordering::SeqCst);
            if now != seen {
                seen = now;
                if let Err(e) = self.sync(true) {
                    break Err(e);
                }
            }
            if let Err(e) = self.wire.fill() {
                break Err(e);
            }
        };
        let _ = self.wire.s.set_read_timeout(Some(READ_TICK));
        match result? {
            true => self.ok(tag, "IDLE terminated"),
            false => self.bad(tag, "Expected DONE"),
        }
    }

    fn cmd_close(&mut self, tag: &str, expunge: bool) -> Res {
        let view = self.selected.take().expect("checked by dispatch");
        if expunge && !view.read_only {
            let mut st = self.shared.lock();
            if let Some(f) = st.folder_mut(&view.folder) {
                let before = f.msgs.len();
                f.msgs.retain(|m| !m.has("\\Deleted"));
                if f.msgs.len() != before {
                    f.bump();
                }
            }
            drop(st);
            self.shared.changed();
        }
        self.ok(tag, if expunge { "CLOSE completed" } else { "UNSELECT completed" })
    }

    fn cmd_expunge(&mut self, tag: &str, args: &[Tok], uid: bool) -> Res {
        if uid && !self.shared.cfg.uidplus {
            return self.bad(tag, "UID EXPUNGE needs UIDPLUS");
        }
        let view = self.selected.as_ref().expect("checked by dispatch");
        if view.read_only {
            return self.no(tag, "Mailbox is read-only");
        }
        let folder = view.folder.clone();
        let set = if uid {
            let Some(s) = args.first().and_then(Tok::atom) else {
                return self.bad(tag, "UID EXPUNGE needs a UID set");
            };
            let max = self.shared.lock().folder(&folder).map(Folder::max_uid).unwrap_or(0);
            match parse_set(s, max) {
                Some(set) => Some(set),
                None => return self.bad(tag, "Invalid UID set"),
            }
        } else {
            None
        };
        {
            let mut st = self.shared.lock();
            if let Some(f) = st.folder_mut(&folder) {
                let before = f.msgs.len();
                f.msgs.retain(|m| !(m.has("\\Deleted") && set.as_ref().map(|s| in_set(s, m.uid)).unwrap_or(true)));
                if f.msgs.len() != before {
                    f.bump();
                }
            }
        }
        self.shared.changed();
        self.sync(false)?;
        self.ok(tag, "EXPUNGE completed")
    }

    /// The (seq, uid) pairs of the view matching a sequence or UID set.
    fn matching(&self, set: &str, uid: bool) -> Option<Vec<(usize, u32)>> {
        let view = self.selected.as_ref()?;
        let max = if uid { view.max_uid() } else { view.uids.len() as u32 };
        let set = parse_set(set, max)?;
        Some(
            view.uids
                .iter()
                .enumerate()
                .filter(|(i, (u, _))| in_set(&set, if uid { *u } else { *i as u32 + 1 }))
                .map(|(i, (u, _))| (i + 1, *u))
                .collect(),
        )
    }

    fn cmd_fetch(&mut self, tag: &str, args: &[Tok], uid: bool) -> Res {
        let (Some(set), Some(items_tok)) = (args.first().and_then(Tok::atom), args.get(1)) else {
            return self.bad(tag, "FETCH needs a set and items");
        };
        let set = set.to_string();
        let mut items = match parse_fetch_items(items_tok) {
            Ok(i) => i,
            Err(e) => return self.bad(tag, &e),
        };
        let mut changed_since = None;
        if let Some(Tok::List(mods)) = args.get(2) {
            let mut i = 0;
            while i < mods.len() {
                if mods[i].is("CHANGEDSINCE") {
                    changed_since = mods.get(i + 1).and_then(Tok::atom).and_then(|n| n.parse::<u64>().ok());
                    if changed_since.is_none() {
                        return self.bad(tag, "CHANGEDSINCE needs a number");
                    }
                    i += 2;
                } else {
                    return self.bad(tag, "Unsupported FETCH modifier");
                }
            }
        }
        let wants_modseq = changed_since.is_some() || items.iter().any(|i| matches!(i, Item::ModSeq));
        if wants_modseq {
            if !self.shared.cfg.condstore {
                return self.bad(tag, "CONDSTORE is not supported");
            }
            self.condstore = true;
        }
        if uid {
            self.sync(false)?;
            items.retain(|i| !matches!(i, Item::Uid));
            items.insert(0, Item::Uid);
        }
        if self.condstore && !items.iter().any(|i| matches!(i, Item::ModSeq)) {
            items.push(Item::ModSeq);
        }
        let Some(targets) = self.matching(&set, uid) else {
            return self.bad(tag, "Invalid sequence set");
        };
        let sets_seen = items.iter().any(Item::sets_seen);
        let shared = self.shared.clone();
        let mut st = shared.lock();
        let view = self.selected.as_mut().expect("checked by dispatch");
        let read_only = view.read_only;
        let Some(f) = st.folder_mut(&view.folder) else {
            drop(st);
            return self.no(tag, "Mailbox is gone");
        };
        let mut out: Vec<u8> = Vec::new();
        let mut flags_changed = false;
        for (seq, u) in targets {
            let Some(pos) = f.pos(u) else { continue };
            if let Some(cs) = changed_since {
                if f.msgs[pos].modseq <= cs {
                    continue;
                }
            }
            if sets_seen && !read_only && !f.msgs[pos].has("\\Seen") {
                let ms = f.bump();
                let m = &mut f.msgs[pos];
                m.flags.push("\\Seen".into());
                m.modseq = ms;
                flags_changed = true;
            }
            let m = &f.msgs[pos];
            out.extend_from_slice(format!("* {seq} FETCH (").as_bytes());
            for (k, item) in items.iter().enumerate() {
                if k > 0 {
                    out.push(b' ');
                }
                item.write(m, &mut out);
            }
            out.extend_from_slice(b")\r\n");
            if items.iter().any(|i| matches!(i, Item::Flags)) {
                if let Some(v) = view.uids.get_mut(seq - 1) {
                    v.1 = m.modseq;
                }
            }
        }
        drop(st);
        if flags_changed {
            self.shared.changed();
        }
        self.wire.send(&out)?;
        self.ok(tag, if uid { "UID FETCH completed" } else { "FETCH completed" })
    }

    fn cmd_store(&mut self, tag: &str, args: &[Tok], uid: bool) -> Res {
        let Some(set) = args.first().and_then(Tok::atom).map(str::to_string) else {
            return self.bad(tag, "STORE needs a set");
        };
        let mut rest = &args[1..];
        let mut unchanged_since = None;
        if let Some(Tok::List(mods)) = rest.first() {
            if mods.len() == 2 && mods[0].is("UNCHANGEDSINCE") && self.shared.cfg.condstore {
                unchanged_since = mods[1].atom().and_then(|n| n.parse::<u64>().ok());
                self.condstore = true;
            } else {
                return self.bad(tag, "Unsupported STORE modifier");
            }
            rest = &rest[1..];
        }
        let Some(op) = rest.first().and_then(Tok::atom).map(str::to_ascii_uppercase) else {
            return self.bad(tag, "STORE needs an operation");
        };
        let silent = op.ends_with(".SILENT");
        let mode = match op.trim_end_matches(".SILENT") {
            "+FLAGS" => '+',
            "-FLAGS" => '-',
            "FLAGS" => '=',
            _ => return self.bad(tag, "Unknown STORE operation"),
        };
        let mut flags: Vec<String> = Vec::new();
        for t in &rest[1..] {
            match t {
                Tok::List(l) => flags.extend(l.iter().filter_map(Tok::text)),
                other => flags.extend(other.text()),
            }
        }
        if uid {
            self.sync(false)?;
        }
        if self.selected.as_ref().map(|v| v.read_only).unwrap_or(true) {
            return self.no(tag, "Mailbox is read-only");
        }
        let Some(targets) = self.matching(&set, uid) else {
            return self.bad(tag, "Invalid sequence set");
        };
        let shared = self.shared.clone();
        let modseq_out = self.condstore;
        let mut st = shared.lock();
        let view = self.selected.as_mut().expect("checked by dispatch");
        let Some(f) = st.folder_mut(&view.folder) else {
            drop(st);
            return self.no(tag, "Mailbox is gone");
        };
        let mut out = String::new();
        let mut modified = Vec::new();
        let mut changed = false;
        for (seq, u) in targets {
            let Some(pos) = f.pos(u) else { continue };
            if let Some(us) = unchanged_since {
                if f.msgs[pos].modseq > us {
                    modified.push(if uid { u } else { seq as u32 });
                    continue;
                }
            }
            let mut new_flags = match mode {
                '=' => Vec::new(),
                _ => f.msgs[pos].flags.clone(),
            };
            for fl in &flags {
                match mode {
                    '-' => new_flags.retain(|x| !x.eq_ignore_ascii_case(fl)),
                    _ => push_flag(&mut new_flags, fl),
                }
            }
            let same = new_flags.len() == f.msgs[pos].flags.len() && new_flags.iter().all(|x| f.msgs[pos].has(x));
            if !same {
                let ms = f.bump();
                let m = &mut f.msgs[pos];
                m.flags = new_flags;
                m.modseq = ms;
                changed = true;
            }
            let m = &f.msgs[pos];
            if let Some(v) = view.uids.get_mut(seq - 1) {
                v.1 = m.modseq;
            }
            if !silent {
                let uid_part = if uid { format!("UID {u} ") } else { String::new() };
                let ms = if modseq_out { format!(" MODSEQ ({})", m.modseq) } else { String::new() };
                out.push_str(&format!("* {seq} FETCH ({uid_part}FLAGS {}{ms})\r\n", flag_list(&m.flags)));
            }
        }
        drop(st);
        if changed {
            self.shared.changed();
        }
        self.wire.send_str(&out)?;
        if modified.is_empty() {
            self.ok(tag, "STORE completed")
        } else {
            modified.sort_unstable();
            self.ok(tag, &format!("[MODIFIED {}] Conditional STORE failed", uid_set_string(&modified)))
        }
    }

    fn cmd_search(&mut self, tag: &str, args: &[Tok], uid: bool) -> Res {
        let mut args = args;
        if args.first().map(|t| t.is("CHARSET")).unwrap_or(false) {
            args = args.get(2..).unwrap_or(&[]);
        }
        let mut keys = Vec::new();
        let mut i = 0;
        while i < args.len() {
            match parse_search_key(args, &mut i) {
                Ok(k) => keys.push(k),
                Err(e) => return self.bad(tag, &e),
            }
        }
        if keys.iter().any(Key::uses_modseq) {
            if !self.shared.cfg.condstore {
                return self.bad(tag, "CONDSTORE is not supported");
            }
            self.condstore = true;
        }
        let key = Key::And(keys);
        if uid {
            self.sync(false)?;
        }
        let found: Vec<u32> = {
            let st = self.shared.lock();
            let view = self.selected.as_ref().expect("checked by dispatch");
            match st.folder(&view.folder) {
                None => Vec::new(),
                Some(f) => {
                    let ctx = SearchCtx { max_uid: view.max_uid(), max_seq: view.uids.len() as u32 };
                    view.uids
                        .iter()
                        .enumerate()
                        .filter_map(|(i, (u, _))| f.get(*u).map(|m| (i as u32 + 1, m)))
                        .filter(|(seq, m)| key.matches(m, *seq, &ctx))
                        .map(|(seq, m)| if uid { m.uid } else { seq })
                        .collect()
                }
            }
        };
        let mut line = String::from("* SEARCH");
        for n in found {
            line.push_str(&format!(" {n}"));
        }
        line.push_str("\r\n");
        self.wire.send_str(&line)?;
        self.ok(tag, "SEARCH completed")
    }

    fn cmd_copy(&mut self, tag: &str, args: &[Tok], uid: bool, mv: bool) -> Res {
        let (Some(set), Some(dest)) = (args.first().and_then(Tok::atom).map(str::to_string), args.get(1).and_then(Tok::text)) else {
            return self.bad(tag, "COPY needs a set and a mailbox");
        };
        if uid {
            self.sync(false)?;
        }
        if mv && self.selected.as_ref().map(|v| v.read_only).unwrap_or(true) {
            return self.no(tag, "Mailbox is read-only");
        }
        let Some(targets) = self.matching(&set, uid) else {
            return self.bad(tag, "Invalid sequence set");
        };
        let source = self.selected.as_ref().expect("checked by dispatch").folder.clone();
        let copied = {
            let mut st = self.shared.lock();
            if st.folder(&dest).is_none() {
                None
            } else {
                let picked: Vec<Picked> = match st.folder(&source) {
                    Some(f) => targets
                        .iter()
                        .filter_map(|(_, u)| f.get(*u))
                        .map(|m| (m.uid, m.raw.clone(), m.flags.clone(), m.internal_date.clone()))
                        .collect(),
                    None => Vec::new(),
                };
                let d = st.folder_mut(&dest).expect("checked above");
                let validity = d.uidvalidity;
                let mut src_uids = Vec::new();
                let mut dst_uids = Vec::new();
                for (u, raw, flags, date) in picked {
                    src_uids.push(u);
                    dst_uids.push(d.add(raw, &flags, Some(date)));
                }
                if mv {
                    if let Some(f) = st.folder_mut(&source) {
                        f.msgs.retain(|m| !src_uids.contains(&m.uid));
                        f.bump();
                    }
                }
                Some((validity, src_uids, dst_uids))
            }
        };
        let Some((validity, src_uids, dst_uids)) = copied else {
            return self.no(tag, "[TRYCREATE] No such mailbox");
        };
        self.shared.changed();
        let copyuid = if self.shared.cfg.uidplus && !src_uids.is_empty() {
            format!("[COPYUID {validity} {} {}] ", uid_set_string(&src_uids), uid_set_string(&dst_uids))
        } else {
            String::new()
        };
        if mv {
            if !copyuid.is_empty() {
                self.wire.send_str(&format!("* OK {copyuid}Moved\r\n"))?;
            }
            self.sync(false)?;
            self.ok(tag, "MOVE completed")
        } else {
            self.sync(false)?;
            self.ok(tag, &format!("{copyuid}COPY completed"))
        }
    }
}

/// A message being copied: (uid, raw, flags, internal date).
type Picked = (u32, Arc<Vec<u8>>, Vec<String>, String);

/// `*` matches anything, `%` anything but the delimiter.
fn glob(pattern: &[u8], name: &[u8]) -> bool {
    match pattern.first() {
        None => name.is_empty(),
        Some(b'*') => (0..=name.len()).any(|i| glob(&pattern[1..], &name[i..])),
        Some(b'%') => {
            let mut i = 0;
            loop {
                if glob(&pattern[1..], &name[i..]) {
                    return true;
                }
                if i >= name.len() || name[i] == DELIMITER as u8 {
                    return false;
                }
                i += 1;
            }
        }
        Some(c) => name.first() == Some(c) && glob(&pattern[1..], &name[1..]),
    }
}

// ── FETCH items ───────────────────────────────────────────────

enum Item {
    Uid,
    Flags,
    Size,
    ModSeq,
    InternalDate,
    /// BODY[spec] / BODY.PEEK[spec] with an optional `<start.count>`.
    Body { peek: bool, spec: String, partial: Option<(usize, Option<usize>)> },
    Rfc822,
    Rfc822Header,
    Rfc822Text,
}

impl Item {
    fn sets_seen(&self) -> bool {
        matches!(self, Item::Body { peek: false, .. } | Item::Rfc822 | Item::Rfc822Text)
    }

    fn write(&self, m: &Msg, out: &mut Vec<u8>) {
        let literal = |out: &mut Vec<u8>, name: &str, data: &[u8]| {
            out.extend_from_slice(format!("{name} {{{}}}\r\n", data.len()).as_bytes());
            out.extend_from_slice(data);
        };
        match self {
            Item::Uid => out.extend_from_slice(format!("UID {}", m.uid).as_bytes()),
            Item::Flags => out.extend_from_slice(format!("FLAGS {}", flag_list(&m.flags)).as_bytes()),
            Item::Size => out.extend_from_slice(format!("RFC822.SIZE {}", m.raw.len()).as_bytes()),
            Item::ModSeq => out.extend_from_slice(format!("MODSEQ ({})", m.modseq).as_bytes()),
            Item::InternalDate => out.extend_from_slice(format!("INTERNALDATE {}", quote(&m.internal_date)).as_bytes()),
            Item::Rfc822 => literal(out, "RFC822", &m.raw),
            Item::Rfc822Header => literal(out, "RFC822.HEADER", split_message(&m.raw).0),
            Item::Rfc822Text => literal(out, "RFC822.TEXT", split_message(&m.raw).1),
            Item::Body { spec, partial, .. } => {
                let data = section_bytes(&m.raw, spec);
                match partial {
                    None => literal(out, &format!("BODY[{spec}]"), &data),
                    Some((start, count)) => {
                        let s = (*start).min(data.len());
                        let e = count.map(|c| (s + c).min(data.len())).unwrap_or(data.len());
                        literal(out, &format!("BODY[{spec}]<{start}>"), &data[s..e]);
                    }
                }
            }
        }
    }
}

fn parse_fetch_items(t: &Tok) -> Result<Vec<Item>, String> {
    match t {
        Tok::List(l) => l.iter().map(|i| parse_fetch_item(i.atom().ok_or("bad FETCH item")?)).collect(),
        Tok::Atom(a) => match a.to_ascii_uppercase().as_str() {
            "FAST" => Ok(vec![Item::Flags, Item::InternalDate, Item::Size]),
            "ALL" | "FULL" => Err("ENVELOPE and BODYSTRUCTURE are not supported by the fake server".into()),
            _ => Ok(vec![parse_fetch_item(a)?]),
        },
        Tok::Str(_) => Err("bad FETCH item".into()),
    }
}

fn parse_fetch_item(a: &str) -> Result<Item, String> {
    let up = a.to_ascii_uppercase();
    Ok(match up.as_str() {
        "UID" => Item::Uid,
        "FLAGS" => Item::Flags,
        "RFC822.SIZE" => Item::Size,
        "MODSEQ" => Item::ModSeq,
        "INTERNALDATE" => Item::InternalDate,
        "RFC822" => Item::Rfc822,
        "RFC822.HEADER" => Item::Rfc822Header,
        "RFC822.TEXT" => Item::Rfc822Text,
        _ if up.starts_with("BODY[") || up.starts_with("BODY.PEEK[") => {
            let open = up.find('[').ok_or("bad BODY item")?;
            let close = up.rfind(']').ok_or("bad BODY item")?;
            let spec = up[open + 1..close].to_string();
            let rest = &up[close + 1..];
            let partial = if rest.is_empty() {
                None
            } else {
                let inner = rest.strip_prefix('<').and_then(|r| r.strip_suffix('>')).ok_or("bad partial")?;
                let (s, c) = match inner.split_once('.') {
                    Some((s, c)) => (s, Some(c.parse::<usize>().map_err(|_| "bad partial")?)),
                    None => (inner, None),
                };
                Some((s.parse::<usize>().map_err(|_| "bad partial")?, c))
            };
            Item::Body { peek: up.starts_with("BODY.PEEK"), spec, partial }
        }
        _ => return Err(format!("FETCH item {a} is not supported by the fake server")),
    })
}

// ── SEARCH ────────────────────────────────────────────────────

enum Key {
    All,
    None,
    Set(String, bool),
    Flag(String, bool),
    Header(String, String),
    Text(String),
    Body(String),
    Larger(usize),
    Smaller(usize),
    ModSeq(u64),
    Not(Box<Key>),
    Or(Box<Key>, Box<Key>),
    And(Vec<Key>),
}

struct SearchCtx {
    max_uid: u32,
    max_seq: u32,
}

impl Key {
    fn uses_modseq(&self) -> bool {
        match self {
            Key::ModSeq(_) => true,
            Key::Not(k) => k.uses_modseq(),
            Key::Or(a, b) => a.uses_modseq() || b.uses_modseq(),
            Key::And(v) => v.iter().any(Key::uses_modseq),
            _ => false,
        }
    }

    fn matches(&self, m: &Msg, seq: u32, ctx: &SearchCtx) -> bool {
        match self {
            Key::All => true,
            Key::None => false,
            Key::Set(s, uid) => {
                let max = if *uid { ctx.max_uid } else { ctx.max_seq };
                parse_set(s, max).map(|set| in_set(&set, if *uid { m.uid } else { seq })).unwrap_or(false)
            }
            Key::Flag(f, on) => m.has(f) == *on,
            Key::Header(name, value) => header_values(&m.raw, name).iter().any(|v| contains_ci(v.as_bytes(), value)),
            Key::Text(t) => contains_ci(&m.raw, t),
            Key::Body(t) => contains_ci(split_message(&m.raw).1, t),
            Key::Larger(n) => m.raw.len() > *n,
            Key::Smaller(n) => m.raw.len() < *n,
            Key::ModSeq(n) => m.modseq >= *n,
            Key::Not(k) => !k.matches(m, seq, ctx),
            Key::Or(a, b) => a.matches(m, seq, ctx) || b.matches(m, seq, ctx),
            Key::And(v) => v.iter().all(|k| k.matches(m, seq, ctx)),
        }
    }
}

fn parse_search_key(t: &[Tok], i: &mut usize) -> Result<Key, String> {
    let tok = t.get(*i).ok_or("missing search key")?;
    *i += 1;
    let text = |i: &mut usize| -> Result<String, String> {
        let v = t.get(*i).and_then(Tok::text).ok_or("missing search argument")?;
        *i += 1;
        Ok(v)
    };
    let a = match tok {
        Tok::List(inner) => {
            let mut keys = Vec::new();
            let mut j = 0;
            while j < inner.len() {
                keys.push(parse_search_key(inner, &mut j)?);
            }
            return Ok(Key::And(keys));
        }
        Tok::Str(_) => return Err("unexpected string in SEARCH".into()),
        Tok::Atom(a) => a.to_ascii_uppercase(),
    };
    let flag = |f: &str, on: bool| Key::Flag(f.to_string(), on);
    Ok(match a.as_str() {
        "ALL" | "OLD" => Key::All,
        "RECENT" => Key::None,
        "NEW" | "UNSEEN" => flag("\\Seen", false),
        "SEEN" => flag("\\Seen", true),
        "ANSWERED" => flag("\\Answered", true),
        "UNANSWERED" => flag("\\Answered", false),
        "FLAGGED" => flag("\\Flagged", true),
        "UNFLAGGED" => flag("\\Flagged", false),
        "DELETED" => flag("\\Deleted", true),
        "UNDELETED" => flag("\\Deleted", false),
        "DRAFT" => flag("\\Draft", true),
        "UNDRAFT" => flag("\\Draft", false),
        "KEYWORD" => Key::Flag(text(i)?, true),
        "UNKEYWORD" => Key::Flag(text(i)?, false),
        "UID" => Key::Set(text(i)?, true),
        "HEADER" => {
            let name = text(i)?;
            Key::Header(name, text(i)?)
        }
        "SUBJECT" | "FROM" | "TO" | "CC" | "BCC" => Key::Header(a.clone(), text(i)?),
        "TEXT" => Key::Text(text(i)?),
        "BODY" => Key::Body(text(i)?),
        "LARGER" => Key::Larger(text(i)?.parse().map_err(|_| "bad LARGER")?),
        "SMALLER" => Key::Smaller(text(i)?.parse().map_err(|_| "bad SMALLER")?),
        "MODSEQ" => {
            // Optional entry name and type before the number.
            if matches!(t.get(*i), Some(Tok::Str(_))) {
                *i += 2;
            }
            Key::ModSeq(text(i)?.parse().map_err(|_| "bad MODSEQ")?)
        }
        "NOT" => Key::Not(Box::new(parse_search_key(t, i)?)),
        "OR" => {
            let x = parse_search_key(t, i)?;
            Key::Or(Box::new(x), Box::new(parse_search_key(t, i)?))
        }
        _ if !a.is_empty() && a.bytes().all(|b| b.is_ascii_digit() || matches!(b, b':' | b',' | b'*')) => Key::Set(a, false),
        _ => return Err(format!("SEARCH key {a} is not supported by the fake server")),
    })
}

// ── SMTP ──────────────────────────────────────────────────────

fn smtp_session(shared: Arc<Shared>, stream: TcpStream) {
    let mut w = Wire::new(stream, shared.clone());
    let _ = smtp_serve(&shared, &mut w);
}

/// The address inside `<...>` after `FROM:` / `TO:`.
fn smtp_path(arg: &str) -> Option<String> {
    let (_, rest) = arg.split_once(':')?;
    let rest = rest.trim();
    let addr = match rest.strip_prefix('<') {
        Some(r) => r.split_once('>')?.0,
        None => rest.split_whitespace().next()?,
    };
    Some(addr.to_string())
}

/// SASL credentials from AUTH PLAIN or AUTH LOGIN (None: undecodable).
fn smtp_auth(w: &mut Wire, mech: &str, ir: Option<String>) -> io::Result<Option<(String, String)>> {
    let text = |b: Vec<u8>| String::from_utf8_lossy(&b).into_owned();
    if mech == "PLAIN" {
        let resp = match ir {
            Some(r) => r,
            None => {
                w.send_str("334 \r\n")?;
                text(w.read_line()?)
            }
        };
        return Ok(b64_decode(resp.trim()).and_then(|d| {
            let p: Vec<&[u8]> = d.split(|b| *b == 0).collect();
            (p.len() == 3).then(|| (String::from_utf8_lossy(p[1]).into_owned(), String::from_utf8_lossy(p[2]).into_owned()))
        }));
    }
    let user = match ir {
        Some(r) => r,
        None => {
            w.send_str("334 VXNlcm5hbWU6\r\n")?;
            text(w.read_line()?)
        }
    };
    w.send_str("334 UGFzc3dvcmQ6\r\n")?;
    let pass = text(w.read_line()?);
    Ok(match (b64_decode(user.trim()), b64_decode(pass.trim())) {
        (Some(u), Some(p)) => Some((text(u), text(p))),
        _ => None,
    })
}

fn smtp_serve(shared: &Arc<Shared>, w: &mut Wire) -> io::Result<()> {
    w.send_str("220 fake.example.com ESMTP Lite fake SMTP ready\r\n")?;
    let mut authed = false;
    let mut from: Option<String> = None;
    let mut rcpt: Vec<String> = Vec::new();
    loop {
        let line = String::from_utf8_lossy(&w.read_line()?).into_owned();
        let (verb, arg) = match line.split_once(' ') {
            Some((v, a)) => (v.to_ascii_uppercase(), a.trim().to_string()),
            None => (line.trim().to_ascii_uppercase(), String::new()),
        };
        match verb.as_str() {
            "EHLO" => w.send_str("250-fake.example.com greets you\r\n250-AUTH PLAIN LOGIN\r\n250-8BITMIME\r\n250 SIZE 67108864\r\n")?,
            "HELO" => w.send_str("250 fake.example.com\r\n")?,
            "AUTH" => {
                let mut parts = arg.split_whitespace();
                let mech = parts.next().unwrap_or("").to_ascii_uppercase();
                let ir = parts.next().map(str::to_string);
                if mech != "PLAIN" && mech != "LOGIN" {
                    w.send_str("504 5.5.4 Unrecognized authentication type\r\n")?;
                    continue;
                }
                match smtp_auth(w, &mech, ir)? {
                    Some((u, p)) if shared.check_login(&u, &p) => {
                        authed = true;
                        w.send_str("235 2.7.0 Authentication successful\r\n")?;
                    }
                    _ => w.send_str("535 5.7.8 Authentication credentials invalid\r\n")?,
                }
            }
            "MAIL" => {
                if !authed {
                    w.send_str("530 5.7.0 Authentication required\r\n")?;
                    continue;
                }
                match smtp_path(&arg) {
                    Some(a) => {
                        from = Some(a);
                        rcpt.clear();
                        w.send_str("250 2.1.0 OK\r\n")?;
                    }
                    None => w.send_str("501 5.5.4 Syntax: MAIL FROM:<address>\r\n")?,
                }
            }
            "RCPT" => {
                if from.is_none() {
                    w.send_str("503 5.5.1 MAIL first\r\n")?;
                    continue;
                }
                match smtp_path(&arg) {
                    Some(a) if a.contains('@') => {
                        rcpt.push(a);
                        w.send_str("250 2.1.5 OK\r\n")?;
                    }
                    _ => w.send_str("501 5.1.3 Bad recipient address syntax\r\n")?,
                }
            }
            "DATA" => {
                if from.is_none() || rcpt.is_empty() {
                    w.send_str("503 5.5.1 RCPT first\r\n")?;
                    continue;
                }
                w.send_str("354 End data with <CR><LF>.<CR><LF>\r\n")?;
                let mut data = Vec::new();
                loop {
                    let l = w.read_line()?;
                    if l == b"." {
                        break;
                    }
                    let l = if l.first() == Some(&b'.') { &l[1..] } else { &l[..] };
                    data.extend_from_slice(l);
                    data.extend_from_slice(b"\r\n");
                    if data.len() > MAX_LITERAL {
                        w.send_str("552 5.3.4 Message too big\r\n")?;
                        return Ok(());
                    }
                }
                let n = {
                    let mut st = shared.lock();
                    st.sent.push(SentMail { from: from.take().unwrap_or_default(), rcpt: std::mem::take(&mut rcpt), data });
                    st.sent.len()
                };
                w.send_str(&format!("250 2.0.0 OK queued as fake{n}\r\n"))?;
            }
            "RSET" => {
                from = None;
                rcpt.clear();
                w.send_str("250 2.0.0 OK\r\n")?;
            }
            "NOOP" => w.send_str("250 2.0.0 OK\r\n")?,
            "VRFY" => w.send_str("252 2.0.0 Cannot verify\r\n")?,
            "QUIT" => {
                w.send_str("221 2.0.0 Bye\r\n")?;
                return Ok(());
            }
            "STARTTLS" => w.send_str("454 4.7.0 TLS not available\r\n")?,
            _ => w.send_str("502 5.5.2 Command not recognized\r\n")?,
        }
    }
}

// ── base64 ────────────────────────────────────────────────────

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn b64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for k in 0..4 {
            if k <= chunk.len() {
                out.push(B64[((n >> (18 - 6 * k)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let mut acc = 0u32;
    let mut bits = 0;
    for c in s.bytes() {
        if c == b'=' {
            break;
        }
        let v = B64.iter().position(|x| *x == c)? as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

// ── synthetic messages ────────────────────────────────────────

/// The Message-ID (no brackets) of synthetic message `i`.
pub fn synth_message_id(i: u32) -> String {
    format!("synth-{i}@example.com")
}

/// The Date header of synthetic message `i`: 2026-11-02 08:00 UTC plus
/// 97 minutes per step, so dates are distinct and increase with `i`.
pub fn synth_date(i: u32) -> String {
    let base = chrono::NaiveDate::from_ymd_opt(2026, 11, 2)
        .and_then(|d| d.and_hms_opt(8, 0, 0))
        .map(|t| t.and_utc())
        .unwrap_or_default();
    (base + chrono::Duration::minutes(97 * i as i64)).format("%a, %d %b %Y %H:%M:%S +0000").to_string()
}

fn synth_headers(i: u32, from: &str, subject: &str, extra: &str) -> String {
    format!(
        "From: {from}\r\nTo: Sam Rivera <sam@example.com>\r\nSubject: {subject}\r\nDate: {}\r\nMessage-ID: <{}>\r\n{extra}MIME-Version: 1.0\r\n",
        synth_date(i),
        synth_message_id(i)
    )
}

fn crlf(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

/// A text/plain message. `from` is a full address (`Ann Lee <ann@example.com>`).
pub fn synth_plain(i: u32, from: &str, subject: &str, body: &str) -> Vec<u8> {
    synth_plain_with(i, from, subject, body, "")
}

fn synth_plain_with(i: u32, from: &str, subject: &str, body: &str, extra: &str) -> Vec<u8> {
    format!(
        "{}Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\n{}\r\n",
        synth_headers(i, from, subject, extra),
        crlf(body)
    )
    .into_bytes()
}

/// A reply in a thread: `thread` holds the earlier messages' `i`, oldest
/// first (In-Reply-To is the last, References all of them).
pub fn synth_reply(i: u32, from: &str, subject: &str, body: &str, thread: &[u32]) -> Vec<u8> {
    let mut extra = String::new();
    if let Some(parent) = thread.last() {
        extra.push_str(&format!("In-Reply-To: <{}>\r\n", synth_message_id(*parent)));
        let refs: Vec<String> = thread.iter().map(|t| format!("<{}>", synth_message_id(*t))).collect();
        extra.push_str(&format!("References: {}\r\n", refs.join(" ")));
    }
    synth_plain_with(i, from, subject, body, &extra)
}

/// A multipart/alternative newsletter: a plain part and an HTML part with a
/// heading, a remote image, a list, a table, a link and a blockquote.
pub fn synth_html(i: u32, from: &str, subject: &str, text: &str) -> Vec<u8> {
    let boundary = format!("alt-{i}-boundary");
    let html = format!(
        "<html><body>\r\n<h1>{subject}</h1>\r\n<p>{text}</p>\r\n\
<p><img src=\"https://images.example.com/banner-{i}.png\" alt=\"Banner\" width=\"600\" height=\"200\"></p>\r\n\
<ul>\r\n<li>Fresh picks for this week</li>\r\n<li>Member prices on 40 items</li>\r\n<li>Free delivery over $50</li>\r\n</ul>\r\n\
<table border=\"1\" cellpadding=\"4\">\r\n<tr><th>Plan</th><th>Price</th></tr>\r\n<tr><td>Basic</td><td>$5</td></tr>\r\n<tr><td>Pro</td><td>$12</td></tr>\r\n</table>\r\n\
<p>Read more on <a href=\"https://www.example.com/news/{i}\">our website</a>.</p>\r\n\
<blockquote>Thanks for being with us since the start.</blockquote>\r\n</body></html>"
    );
    format!(
        "{}Content-Type: multipart/alternative; boundary=\"{boundary}\"\r\n\r\n\
--{boundary}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\n{}\r\n\
--{boundary}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\n{html}\r\n\
--{boundary}--\r\n",
        synth_headers(i, from, subject, ""),
        crlf(text)
    )
    .into_bytes()
}

/// A multipart/mixed message with a text part and a small PDF attachment
/// named `report-<i>.pdf`.
pub fn synth_with_attachment(i: u32, from: &str, subject: &str, body: &str) -> Vec<u8> {
    let boundary = format!("mixed-{i}-boundary");
    let pdf = b"%PDF-1.4\n1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n\
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj\n\
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >> endobj\n\
trailer << /Root 1 0 R >>\n%%EOF\n";
    let encoded = b64_encode(pdf);
    let lines: Vec<&str> = encoded
        .as_bytes()
        .chunks(76)
        .map(|c| std::str::from_utf8(c).unwrap_or_default())
        .collect();
    format!(
        "{}Content-Type: multipart/mixed; boundary=\"{boundary}\"\r\n\r\n\
--{boundary}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\n{}\r\n\
--{boundary}\r\nContent-Type: application/pdf; name=\"report-{i}.pdf\"\r\n\
Content-Disposition: attachment; filename=\"report-{i}.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n\
--{boundary}--\r\n",
        synth_headers(i, from, subject, ""),
        crlf(body),
        lines.join("\r\n")
    )
    .into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizer_handles_sections_literals_and_lists() {
        let toks = tokenize(b"a1 UID FETCH 1:* (UID BODY.PEEK[HEADER.FIELDS (SUBJECT FROM)]<0.10>) (CHANGEDSINCE 5)").unwrap();
        let Tok::List(items) = &toks[4] else { panic!("{toks:?}") };
        assert_eq!(items[1].atom(), Some("BODY.PEEK[HEADER.FIELDS (SUBJECT FROM)]<0.10>"));
        let toks = tokenize(b"a2 APPEND \"Sent Items\" (\\Seen) {5}\r\nhello").unwrap();
        assert_eq!(toks[2].text().as_deref(), Some("Sent Items"));
        assert!(matches!(&toks[4], Tok::Str(b) if b == b"hello"));
        assert_eq!(literal_suffix(b"a APPEND x {12}"), Some((12, true)));
        assert_eq!(literal_suffix(b"a APPEND x {12+}"), Some((12, false)));
    }

    #[test]
    fn sets_and_globs() {
        assert_eq!(parse_set("1,3:5,9:*", 12), Some(vec![(1, 1), (3, 5), (9, 12)]));
        assert_eq!(parse_set("20:*", 12), Some(vec![(12, 20)]));
        assert_eq!(uid_set_string(&[1, 2, 3, 7, 9, 10]), "1:3,7,9:10");
        assert!(glob(b"*", b"Work/Projects"));
        assert!(!glob(b"%", b"Work/Projects"));
        assert!(glob(b"Work/%", b"Work/Projects"));
    }

    #[test]
    fn base64_round_trips() {
        for s in ["", "a", "ab", "abc", "\0sam@example.com\0test"] {
            assert_eq!(b64_decode(&b64_encode(s.as_bytes())).unwrap(), s.as_bytes());
        }
        assert_eq!(b64_encode(b"Username:"), "VXNlcm5hbWU6");
    }

    #[test]
    fn sections_and_headers() {
        let raw = synth_reply(3, "Ann <ann@example.com>", "Re: plan", "ok", &[1, 2]);
        assert_eq!(header_values(&raw, "in-reply-to"), vec![format!("<{}>", synth_message_id(2))]);
        let fields = section_bytes(&raw, "HEADER.FIELDS (SUBJECT)");
        assert_eq!(fields, b"Subject: Re: plan\r\n\r\n");
        assert!(section_bytes(&raw, "TEXT").starts_with(b"ok"));
        assert_ne!(synth_date(1), synth_date(2));
    }
}
