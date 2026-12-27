//! Settings › Assistant › Tools: the MCP servers the assistant may use.
//!
//! Lite's apps are found by themselves and can only be turned off; the user's
//! own servers are added here. The list, what is on and what was agreed to are
//! [`lite_mcp::servers`]'s, which the chat reads too; this page keeps only what
//! it shows. Everything that starts a program, reaches an address or reads many
//! files runs on a thread and comes back through a channel.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lite_core::bus;
use lite_core::theme::{accent, dim, fg};
use lite_mcp::client::{can_isolate, McpError, Options};
use lite_mcp::servers::{self, tool_print, words, How, Server, START_TIMEOUT};
use lite_mcp::{import, signin, Choices, Described, ToolInfo, UserServer};
use lite_ui::anim::{Anim, Ease, NORMAL};
use lite_ui::button::IconButton;
use lite_ui::clipboard::Clipboard;
use lite_ui::dialog::{Confirm, DialogEvent, Form, Prompt};
use lite_ui::feedback::Toast;
use lite_ui::layout::{self, Pos, Row, GROUP_GAP};
use lite_ui::widgets::{self, SWITCH_H, SWITCH_W};
use lite_ui::{i18n, icon, icons, inside, Canvas, Key, Text, R};

use crate::cols::Cols;
use crate::{Hit, View};

/// A point of the page that does something (rows by their place in the list).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ToolHit {
    Open(usize),
    /// The switch of a server; of a tool of the open one.
    Server(usize),
    Tool(usize),
    Add,
    Paste,
    Edit,
    Remove,
    Test,
    SignIn,
    /// Ask again before each use.
    Forget,
}

/// Where a pasted text goes.
#[derive(Clone, Copy, PartialEq)]
enum PasteTo {
    Import,
    Field,
}

/// What a field of the edit form is.
#[derive(Clone, PartialEq)]
enum Part {
    Name,
    Command,
    Dir,
    Env(String),
    MoreEnv,
    Isolated,
    Url,
    Token,
    Header(String),
    MoreHeaders,
    ClientId,
    ClientSecret,
}

pub struct Edit {
    form: Form,
    parts: Vec<Part>,
    server: UserServer,
}

pub enum Dialog {
    Add(Prompt),
    Edit(Box<Edit>),
    /// What is about to be allowed, and the form it came from.
    Allow(Box<Form>, Box<UserServer>, Option<Box<Edit>>),
    Remove(Confirm, String),
}

/// A server as the page shows it.
struct Item {
    id: String,
    name: String,
    summary: String,
    icon: String,
    /// The user's own.
    own: bool,
    tools: Option<Vec<ToolInfo>>,
    found: bool,
    error: Option<String>,
}

enum Ev {
    List(u64, Vec<Item>, bool),
    Tools(String, Vec<ToolInfo>),
    /// A test or a sign-in ended: how many tools, or the error's kind and what
    /// the server wrote.
    Done(String, Result<usize, (String, String)>),
}

struct Busy {
    stop: Arc<AtomicBool>,
    signing: bool,
}

pub struct Page {
    items: Option<Vec<Item>>,
    choices: Choices,
    open: Option<String>,
    busy: HashMap<String, Busy>,
    /// What a failing server wrote, until it works.
    said: HashMap<String, String>,
    pub dialog: Option<Dialog>,
    pub toast: Toast,
    clip: Option<Clipboard>,
    paste_to: PasteTo,
    link: Option<(Sender<Ev>, Receiver<Ev>, UnixStream, Arc<UnixStream>)>,
    /// The list asked for last: an older one that comes late is dropped.
    asked: u64,
    /// When the question about running something came up: an Enter meant for the
    /// form before it does not answer it.
    asked_at: Option<Instant>,
    /// The switch that moves.
    flip: Option<(ToolHit, Anim)>,
}

impl Default for Page {
    fn default() -> Page {
        Page {
            items: None,
            choices: Choices::default(),
            open: None,
            busy: HashMap::new(),
            said: HashMap::new(),
            dialog: None,
            toast: Toast::default(),
            clip: None,
            paste_to: PasteTo::Import,
            link: None,
            asked: 0,
            asked_at: None,
            flip: None,
        }
    }
}

const BTN: f32 = 34.0;
const ICON: f32 = 24.0;
const CHEVRON: f32 = 24.0;

fn tr(key: &str) -> &'static str {
    i18n::tn("lite.settings.tools", key)
}

fn named(key: &str, name: &str) -> String {
    i18n::tf(&format!("lite.settings.tools.{key}"), &[("name", name)])
}

fn count(n: usize) -> String {
    i18n::tp("lite.settings.tools.count", n as i64, &[])
}

/// The words for an error, by [`McpError::kind`].
fn error_text(kind: &str) -> &'static str {
    tr(match kind {
        "not_found" | "not_program" => "error.not_found",
        "folder" => "error.folder",
        "closed" | "start" => "error.closed",
        "timeout" => "error.timeout",
        "refused" | "no_address" => "error.refused",
        "certificate" => "error.certificate",
        "sign_in" => "error.sign_in",
        "client_id" => "error.client_id",
        "plain" => "error.plain",
        "address" | "header" => "error.address",
        "approval" => "waits",
        "curl" => "error.curl",
        _ => "error.answer",
    })
}

fn load(lang: &str) -> (Vec<Item>, bool) {
    let (choices, broken) = Choices::load_or_set_aside();
    let items = servers::all(lang, &choices)
        .into_iter()
        .map(|s| {
            let tools = s.cached().map(|d| d.tools);
            match s {
                Server::App(e) => Item { icon: lite_core::apps::library_icon(&e.id), summary: plain_summary(&e.name, &e.summary), id: e.id, name: e.name, own: false, tools, found: true, error: None },
                Server::User(u) => Item { icon: if u.remote() { "ui/globe" } else { "ui/plugins" }.into(), summary: u.summary(), own: true, tools, found: u.found(), error: u.last_error(), id: u.id, name: u.name },
            }
        })
        .collect();
    (items, broken)
}

/// `Clock: alarms and timers` under the name Clock: only what is new.
fn plain_summary(name: &str, summary: &str) -> String {
    let rest = summary.strip_prefix(name).and_then(|r| r.strip_prefix(": ")).unwrap_or(summary);
    let mut c = rest.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// The variables and headers that came without their value (several servers
/// pasted at once): they are asked for before the server is turned on.
fn empty(s: &UserServer) -> Vec<String> {
    let (How::Command { env: v, .. } | How::Remote { headers: v, .. }) = &s.how;
    v.iter().filter(|(_, v)| v.is_empty()).map(|(k, _)| k.clone()).collect()
}

/// The chat takes the change now.
fn tell() {
    bus::send(bus::CHAT, "reload");
}

/// What was typed or pasted, as servers.
fn read(text: &str) -> Vec<import::Found> {
    let found = import::parse(text);
    let w = words(text);
    if found.is_empty() && w.len() == 1 && !text.contains(['{', '}', '[', ':', '"']) {
        // One word typed here is a program.
        return vec![import::Found { server: UserServer::new(&w[0], How::Command { command: w[0].clone(), args: vec![], env: vec![], dir: String::new(), isolated: false }), missing: vec![] }];
    }
    found
}

/// `NAME=value` words as pairs; the name of the first that is none.
fn variables(text: &str) -> Result<Vec<(String, String)>, ()> {
    words(text)
        .into_iter()
        .map(|w| match w.split_once('=') {
            Some((k, v)) if !k.is_empty() && !k.contains(char::is_whitespace) => Ok((k.to_string(), v.to_string())),
            _ => Err(()),
        })
        .collect()
}

/// What is about to run, whole: the command, its folder and the names of its
/// variables (one of them can change what a program does); or the address.
fn exactly(s: &UserServer) -> String {
    let mut out = s.command_line();
    if let How::Command { env, dir, .. } = &s.how {
        if !dir.is_empty() {
            out += &format!("\n{}: {}", tr("folder"), servers::quote(dir));
        }
        if !env.is_empty() {
            out += &format!("\n{}: {}", tr("variables"), env.iter().map(|(k, _)| servers::quote(k)).collect::<Vec<_>>().join(", "));
        }
    }
    // A word without spaces does not wrap: long ones are parted to be seen.
    let mut shown = String::with_capacity(out.len() + 16);
    for w in out.split_inclusive(char::is_whitespace) {
        let long = w.chars().count() > 36;
        let mut run = 0;
        for c in w.chars() {
            shown.push(c);
            run += 1;
            if long && (run == 35 || run > 20 && "/=&,?".contains(c)) {
                shown.push('\n');
                run = 0;
            }
        }
    }
    shown
}

impl Edit {
    fn new(server: UserServer, missing: &[String]) -> Edit {
        let mut f = Form::new(if server.id.is_empty() { tr("add") } else { &server.name }, tr("save"), i18n::t("common.cancel"));
        let mut parts = vec![Part::Name];
        let secret = |f: Form, label: &str, value: &str| {
            let mut f = f.password(label, "");
            if let Some(l) = f.fields.last_mut() {
                l.field.set(value);
            }
            f
        };
        f = f.text(tr("name"), &server.name, "");
        match &server.how {
            How::Command { env, dir, isolated, .. } => {
                f = f.text(tr("command"), &server.command_line(), "").text(tr("folder"), dir, "");
                parts.extend([Part::Command, Part::Dir]);
                for (k, v) in env {
                    f = secret(f, k, v);
                    parts.push(Part::Env(k.clone()));
                }
                f = f.text(tr("variables"), "", tr("variables.hint"));
                parts.push(Part::MoreEnv);
                if can_isolate() {
                    f = f.toggle(tr("isolated"), tr("isolated.hint"), *isolated);
                    parts.push(Part::Isolated);
                }
            }
            How::Remote { url, headers, token, client_id, client_secret } => {
                f = secret(f.text(tr("address"), url, ""), tr("token"), token);
                parts.extend([Part::Url, Part::Token]);
                for (k, v) in headers {
                    f = secret(f, k, v);
                    parts.push(Part::Header(k.clone()));
                }
                f = f.text(tr("header"), "", tr("header.hint"));
                parts.push(Part::MoreHeaders);
                // Only for a service that asked for it: most never do.
                if !client_id.is_empty() || server.last_error().as_deref() == Some("client_id") {
                    f = secret(f.text(tr("client_id"), client_id, ""), tr("client_secret"), client_secret);
                    parts.extend([Part::ClientId, Part::ClientSecret]);
                }
            }
        }
        for fl in &mut f.fields {
            fl.field.max_len = 8000;
        }
        if !missing.is_empty() {
            f.note = named("missing", &missing.join(", "));
            let first = parts.iter().position(|p| matches!(p, Part::Env(k) | Part::Header(k) if missing.contains(k)));
            f.set_focus(first.or(Some(0)));
        }
        Edit { form: f, parts, server }
    }

    /// The server as the form has it, or the words for what is wrong.
    fn read(&self) -> Result<UserServer, &'static str> {
        let value = |p: &Part| self.parts.iter().position(|q| q == p).map(|i| self.form.value(i).trim().to_string()).unwrap_or_default();
        let filled = |env: bool| -> Vec<(String, String)> {
            self.parts
                .iter()
                .enumerate()
                .filter_map(|(i, p)| match p {
                    Part::Env(k) if env => Some((k.clone(), self.form.value(i).to_string())),
                    Part::Header(k) if !env => Some((k.clone(), self.form.value(i).trim().to_string())),
                    _ => None,
                })
                // An emptied value takes the name away.
                .filter(|(_, v)| !v.is_empty())
                .collect()
        };
        let add = |mut to: Vec<(String, String)>, more: Vec<(String, String)>| {
            for (k, v) in more {
                to.retain(|(o, _)| *o != k);
                to.push((k, v));
            }
            to
        };
        let mut s = self.server.clone();
        s.name = value(&Part::Name);
        s.how = match &self.server.how {
            How::Command { command, args, .. } => {
                let line = value(&Part::Command);
                let (command, args) = if line == self.server.command_line() {
                    (command.clone(), args.clone())
                } else {
                    let mut w = words(&line);
                    if w.is_empty() {
                        return Err(tr("error.not_found"));
                    }
                    (w.remove(0), w)
                };
                let isolated = self.parts.iter().position(|p| *p == Part::Isolated).is_some_and(|i| self.form.is_on(i));
                How::Command { command, args, env: add(filled(true), variables(&value(&Part::MoreEnv)).map_err(|()| tr("variables.hint"))?), dir: value(&Part::Dir), isolated }
            }
            How::Remote { .. } => {
                let url = value(&Part::Url);
                let u = lite_mcp::url::Url::parse(&url).map_err(|e| error_text(e.kind()))?;
                if !u.https && !u.loopback() && !u.plain_private() {
                    return Err(error_text("plain"));
                }
                let more = value(&Part::MoreHeaders);
                let more = match more.split_once(':') {
                    Some((k, v)) if !k.trim().is_empty() => vec![(k.trim().to_string(), v.trim().to_string())],
                    None if more.is_empty() => vec![],
                    _ => return Err(tr("header.hint")),
                };
                let token = value(&Part::Token);
                let token = token.strip_prefix("Bearer ").unwrap_or(&token).trim().to_string();
                How::Remote { url, headers: add(filled(false), more), token, client_id: value(&Part::ClientId), client_secret: value(&Part::ClientSecret) }
            }
        };
        Ok(s)
    }
}

impl Page {
    /// The page comes on screen.
    pub fn show(&mut self) {
        if self.link.is_none() {
            if let Ok((r, w)) = UnixStream::pair() {
                let _ = r.set_nonblocking(true);
                let (tx, rx) = channel();
                self.link = Some((tx, rx, r, Arc::new(w)));
            }
        }
        self.reload();
    }

    /// The page went off screen: what runs for it ends.
    pub fn hidden(&mut self) {
        for (_, b) in self.busy.drain() {
            b.stop.store(true, Ordering::Relaxed);
        }
        self.dialog = None;
        self.clip = None;
        self.link = None;
        self.open = None;
        self.flip = None;
        // Read again next time; the list costs memory nobody looks at.
        self.items = None;
        self.said.clear();
    }

    pub fn loading(&self) -> bool {
        self.items.is_none()
    }

    /// The name in the header.
    pub fn title(&self) -> Option<&str> {
        self.item().map(|i| i.name.as_str())
    }

    /// Back within the page; false when it is at its list.
    pub fn back(&mut self) -> bool {
        self.open.take().is_some()
    }

    fn item(&self) -> Option<&Item> {
        let id = self.open.as_deref()?;
        self.items.as_ref()?.iter().find(|i| i.id == id)
    }

    /// Runs `f` on a thread with a way to send events.
    fn spawn(&self, f: impl FnOnce(&dyn Fn(Ev)) + Send + 'static) {
        let Some((tx, _, _, wake)) = &self.link else { return };
        let (tx, wake) = (tx.clone(), wake.clone());
        let _ = std::thread::Builder::new().name("tools".into()).spawn(move || {
            f(&|e| {
                if tx.send(e).is_ok() {
                    let _ = (&*wake).write(&[1]);
                }
            })
        });
    }

    fn reload(&mut self) {
        self.asked += 1;
        let (n, lang) = (self.asked, i18n::language());
        self.choices = Choices::load().unwrap_or_default();
        self.spawn(move |send| {
            let (items, broken) = load(lang);
            // Apps installed or updated since: their tools are read once.
            let unread: Vec<String> = items.iter().filter(|i| !i.own && i.tools.is_none()).map(|i| i.id.clone()).collect();
            send(Ev::List(n, items, broken));
            if unread.is_empty() {
                return;
            }
            for e in lite_mcp::catalog::discover(lang).into_iter().filter(|e| unread.contains(&e.id)) {
                if let Ok(d) = e.describe(lite_mcp::pool::DEFAULT_START_TIMEOUT) {
                    send(Ev::Tools(e.id, d.tools));
                }
            }
        });
    }

    /// Changes the shared list; the chat and this page take it at once.
    fn edit<R>(&mut self, f: impl FnOnce(&mut Choices) -> R) -> Option<R> {
        match Choices::edit(f) {
            Ok((c, r)) => {
                self.choices = c;
                tell();
                Some(r)
            }
            Err(_) => {
                self.toast.show(tr("not_saved").into(), true);
                None
            }
        }
    }

    // ---------- tests and sign-ins ----------

    /// Starts the server `id` (after signing in, when asked) and reads its tools.
    fn try_out(&mut self, id: &str, sign: bool) {
        let Some(s) = self.choices.user(id).cloned() else { return };
        if self.busy.contains_key(id) || s.needs_ok() {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        self.busy.insert(id.to_string(), Busy { stop: stop.clone(), signing: sign });
        self.said.remove(id);
        let page = tr("signed").to_string();
        self.spawn(move |send| {
            let said = Mutex::new(String::new());
            let halt = || stop.load(Ordering::Relaxed);
            let run = || -> Result<Described, McpError> {
                if sign {
                    signin::sign_in(&s, &|url| { crate::tailscale::open_url(url); }, &page, &halt)?;
                }
                s.describe(Options { timeout: START_TIMEOUT, stop: &halt, errors: Some(&said) })
            };
            let r = run().map(|d| d.tools.len()).map_err(|e| {
                let mut text = said.lock().map(|t| t.clone()).unwrap_or_default();
                if let McpError::Rpc { message, .. } = &e {
                    text = s.redact(message);
                }
                (e.kind().to_string(), text)
            });
            send(Ev::Done(s.id.clone(), r));
        });
    }

    fn done(&mut self, id: String, r: Result<usize, (String, String)>) {
        self.busy.remove(&id);
        let (msg, bad) = match r {
            Ok(n) => (format!("{} · {}", tr("works"), count(n)), false),
            Err((k, _)) if k == "stopped" => return self.reload(),
            Err((k, text)) => {
                // The last lines are the ones that say why.
                let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
                let tail = lines[lines.len().saturating_sub(4)..].join("\n");
                if !tail.is_empty() {
                    self.said.insert(id, tail.chars().filter(|c| !c.is_control() || *c == '\n').take(400).collect());
                }
                (error_text(&k).to_string(), true)
            }
        };
        self.toast.show(msg, bad);
        tell();
        self.reload();
    }

    // ---------- adding ----------

    /// Takes what was pasted or typed: one server opens in the form, several
    /// are added turned off, each to be allowed on its own. Nothing runs.
    pub fn import(&mut self, text: &str, view: &Text, win: (f32, f32)) {
        let mut found = read(text);
        match found.len() {
            0 => self.toast.show(tr("nothing").into(), true),
            1 => {
                let f = found.remove(0);
                self.form(Edit::new(f.server, &f.missing), view, win);
            }
            _ => {
                let ok = self.edit(|c| {
                    for f in found {
                        let mut s = f.server;
                        s.on = false;
                        c.put(s);
                    }
                });
                if ok.is_some() {
                    self.toast.show(tr("added").into(), false);
                    self.reload();
                }
            }
        }
    }

    fn form(&mut self, mut e: Edit, text: &Text, win: (f32, f32)) {
        e.form.layout(text, win.0, win.1);
        self.dialog = Some(Dialog::Edit(Box::new(e)));
    }

    /// Saves `s`; first shows what it is about to allow, when it must be.
    fn save(&mut self, s: UserServer, from: Option<Box<Edit>>, text: &Text, win: (f32, f32)) {
        if s.needs_ok() {
            // A form, for its text scrolls: a long command is there to its end.
            let mut f = Form::new(tr(if s.remote() { "plain.ask" } else { "run.ask" }), tr("allow"), i18n::t("common.cancel"));
            f.note = exactly(&s);
            f.error = if s.remote() { tr("plain.why").into() } else { tr("run.why").into() };
            f.layout(text, win.0, win.1);
            self.asked_at = Some(Instant::now());
            self.dialog = Some(Dialog::Allow(Box::new(f), Box::new(s), from));
            return;
        }
        self.dialog = None;
        if let Some(id) = self.edit(|c| c.put(s)) {
            self.open = Some(id.clone());
            self.reload();
            self.try_out(&id, false);
        }
    }

    // ---------- presses ----------

    fn flip(&mut self, h: ToolHit, on: bool) {
        let mut a = Anim::new(if on { 0.0 } else { 1.0 });
        a.to(if on { 1.0 } else { 0.0 }, NORMAL, Ease::OutCubic);
        self.flip = Some((h, a));
    }

    pub fn click(&mut self, h: ToolHit, text: &Text, win: (f32, f32)) {
        match h {
            ToolHit::Open(i) => self.open = self.items.as_ref().and_then(|v| v.get(i)).map(|i| i.id.clone()),
            ToolHit::Server(i) => {
                let Some(id) = self.items.as_ref().and_then(|v| v.get(i)).map(|i| i.id.clone()) else { return };
                let on = !self.choices.is_on(&id);
                match self.choices.user(&id).cloned() {
                    Some(mut s) if on && !empty(&s).is_empty() => {
                        s.on = true;
                        let names = empty(&s);
                        self.form(Edit::new(s, &names), text, win);
                    }
                    Some(mut s) if on && s.needs_ok() => {
                        s.on = true;
                        self.save(s, None, text, win);
                    }
                    _ => {
                        if self.edit(|c| c.set_on(&id, on)).is_some() {
                            self.flip(h, on);
                            if on && self.choices.user(&id).is_some_and(|s| s.cached().is_none()) {
                                self.try_out(&id, false);
                            }
                        }
                    }
                }
            }
            ToolHit::Tool(i) => {
                let Some((id, tool)) = self.item().and_then(|it| Some((it.id.clone(), it.tools.as_ref()?.get(i)?.name.clone()))) else { return };
                let on = !self.choices.tool_on(&id, &tool);
                if self.edit(|c| c.set_tool(&id, &tool, on)).is_some() {
                    self.flip(h, on);
                }
            }
            ToolHit::Add => {
                let mut p = Prompt::new(tr("add.desc").into(), "", i18n::t("common.ok"), i18n::t("common.cancel"));
                p.field.max_len = 60_000;
                p.layout(text, win.0, win.1);
                self.dialog = Some(Dialog::Add(p));
            }
            ToolHit::Paste => self.paste(PasteTo::Import, text, win),
            ToolHit::Edit => {
                if let Some(s) = self.open.as_deref().and_then(|id| self.choices.user(id)).cloned() {
                    self.form(Edit::new(s, &[]), text, win);
                }
            }
            ToolHit::Remove => {
                if let Some(s) = self.open.as_deref().and_then(|id| self.choices.user(id)) {
                    let mut c = Confirm::new(named("remove.ask", &s.name), tr("remove"), i18n::t("common.cancel"), true);
                    c.layout(text, win.0, win.1);
                    self.dialog = Some(Dialog::Remove(c, s.id.clone()));
                }
            }
            ToolHit::Test | ToolHit::SignIn => {
                let Some(id) = self.open.clone() else { return };
                match self.busy.get(&id) {
                    // The same button ends what runs.
                    Some(b) => b.stop.store(true, Ordering::Relaxed),
                    None => match self.choices.user(&id).cloned() {
                        Some(s) if s.needs_ok() => self.save(s, None, text, win),
                        Some(_) => self.try_out(&id, h == ToolHit::SignIn),
                        None => {}
                    },
                }
            }
            ToolHit::Forget => {
                if let Some(id) = self.open.clone() {
                    self.edit(|c| c.disallow(&id));
                }
            }
        }
    }

    fn dialog_event(&mut self, e: DialogEvent, text: &Text, win: (f32, f32)) {
        match e {
            DialogEvent::Cancel => {
                // From the question back to the form it came from.
                self.dialog = match self.dialog.take() {
                    Some(Dialog::Allow(_, _, Some(form))) => Some(Dialog::Edit(form)),
                    _ => None,
                };
            }
            DialogEvent::Submit => match self.dialog.take() {
                Some(Dialog::Add(p)) => self.import(p.value(), text, win),
                Some(Dialog::Edit(mut e)) => match e.read() {
                    Ok(s) => self.save(s, Some(e), text, win),
                    Err(why) => {
                        e.form.error = why.to_string();
                        e.form.layout(text, win.0, win.1);
                        self.dialog = Some(Dialog::Edit(e));
                    }
                },
                Some(Dialog::Allow(_, mut s, _)) => {
                    s.agree();
                    self.save(*s, None, text, win);
                }
                Some(Dialog::Remove(_, id)) => {
                    if let Some(b) = self.busy.remove(&id) {
                        b.stop.store(true, Ordering::Relaxed);
                    }
                    if self.edit(|c| c.remove(&id)).is_some() {
                        self.open = None;
                        self.reload();
                    }
                }
                None => {}
            },
            _ => {}
        }
    }

    pub fn key(&mut self, k: Key, text: &Text, win: (f32, f32)) -> bool {
        use lite_ui::keys::code::{ENTER, ESC};
        if k.ctrl && k.letter == Some('v') && matches!(self.dialog, Some(Dialog::Add(_) | Dialog::Edit(_))) {
            self.paste(PasteTo::Field, text, win);
            return true;
        }
        let e = match &mut self.dialog {
            Some(Dialog::Add(p)) => p.key(k),
            Some(Dialog::Edit(e)) => e.form.key(k),
            Some(Dialog::Allow(..)) if k.code == ENTER && self.asked_at.is_some_and(|t| t.elapsed() < Duration::from_millis(700)) => DialogEvent::None,
            Some(Dialog::Allow(f, ..)) => f.key(k),
            Some(Dialog::Remove(..)) => match k.code {
                ESC => DialogEvent::Cancel,
                ENTER => DialogEvent::Submit,
                _ => DialogEvent::None,
            },
            None if k.code == ESC => return self.back(),
            None => return false,
        };
        self.dialog_event(e, text, win);
        true
    }

    pub fn dialog_press(&mut self, text: &Text, x: f32, y: f32, win: (f32, f32)) {
        let e = match &mut self.dialog {
            Some(Dialog::Add(p)) => p.press(text, x, y),
            Some(Dialog::Edit(e)) => e.form.press(text, x, y),
            Some(Dialog::Allow(f, ..)) => f.press(text, x, y),
            Some(Dialog::Remove(c, _)) => {
                if inside(c.ok_r, x, y) {
                    DialogEvent::Submit
                } else if inside(c.cancel_r, x, y) || !inside(c.card, x, y) {
                    DialogEvent::Cancel
                } else {
                    DialogEvent::None
                }
            }
            None => DialogEvent::None,
        };
        self.dialog_event(e, text, win);
    }

    /// The wheel over the form; false when there is none.
    pub fn dialog_scroll(&mut self, dy: f32) -> bool {
        if let Some(f) = self.scrolling_form() {
            f.scroll.by(dy);
        }
        self.dialog.is_some()
    }

    pub fn paint_dialog(&mut self, cv: &mut Canvas, text: &mut Text, w: f32, h: f32, hover: [f32; 2]) {
        use lite_ui::dialog::FormPart;
        let win = (0.0, 0.0, w, h);
        match &mut self.dialog {
            Some(Dialog::Add(p)) => {
                p.layout(text, w, h);
                p.paint(cv, text, win, hover);
            }
            Some(Dialog::Remove(c, _)) => {
                c.layout(text, w, h);
                c.paint(cv, text, win, hover);
            }
            _ => {}
        }
        if let Some(f) = self.scrolling_form() {
            f.layout(text, w, h);
            f.paint(cv, text, win, |p| match p {
                FormPart::Cancel => hover[0],
                FormPart::Submit => hover[1],
                FormPart::Field(_) => 0.0,
            });
        }
    }

    fn scrolling_form(&mut self) -> Option<&mut Form> {
        match &mut self.dialog {
            Some(Dialog::Edit(e)) => Some(&mut e.form),
            Some(Dialog::Allow(f, ..)) => Some(f),
            _ => None,
        }
    }

    pub fn dialog_buttons(&self) -> Option<[R; 2]> {
        Some(match self.dialog.as_ref()? {
            Dialog::Add(p) => [p.cancel_r, p.ok_r],
            Dialog::Edit(e) => [e.form.cancel_r, e.form.submit_r],
            Dialog::Allow(f, ..) => [f.cancel_r, f.submit_r],
            Dialog::Remove(c, _) => [c.cancel_r, c.ok_r],
        })
    }

    /// The switches and the form's scroll that move; false when all is still.
    pub fn animating(&self) -> bool {
        self.flip.as_ref().is_some_and(|f| f.1.running()) || self.scrolls()
    }

    pub fn moves(&self, h: ToolHit) -> bool {
        self.flip.as_ref().is_some_and(|f| f.0 == h && f.1.running())
    }

    pub fn scrolls(&self) -> bool {
        match &self.dialog {
            Some(Dialog::Edit(e)) => e.form.scroll.running(),
            Some(Dialog::Allow(f, ..)) => f.scroll.running(),
            _ => false,
        }
    }

    fn knob(&self, h: ToolHit, on: bool) -> f32 {
        match &self.flip {
            Some((f, a)) if *f == h && a.running() => a.value(),
            _ => on as u8 as f32,
        }
    }

    // ---------- clipboard and events ----------

    fn paste(&mut self, to: PasteTo, text: &Text, win: (f32, f32)) {
        if self.clip.is_none() {
            self.clip = Clipboard::connect();
        }
        self.paste_to = to;
        let got = self.clip.as_mut().and_then(Clipboard::request);
        if let Some(t) = got {
            self.pasted(&t, text, win);
        } else if to == PasteTo::Import && self.clip.as_ref().and_then(Clipboard::paste_fd).is_none() {
            self.toast.show(tr("nothing").into(), true);
        }
    }

    fn pasted(&mut self, t: &str, text: &Text, win: (f32, f32)) {
        match &mut self.dialog {
            Some(Dialog::Edit(e)) if self.paste_to == PasteTo::Field => {
                if let Some(i) = e.form.focus() {
                    e.form.fields[i].field.insert(t.trim());
                }
            }
            // A file, not a word: it needs no OK to be read.
            Some(Dialog::Add(_)) if t.contains(['{', '\n']) => {
                self.dialog = None;
                self.import(t, text, win);
            }
            Some(Dialog::Add(p)) => {
                p.field.insert(t.trim());
            }
            _ if self.paste_to == PasteTo::Import => self.import(t, text, win),
            _ => {}
        }
    }

    pub fn fds(&self) -> Vec<BorrowedFd<'_>> {
        let mut v = Vec::new();
        if let Some((_, _, r, _)) = &self.link {
            v.push(r.as_fd());
            if let Some(c) = &self.clip {
                v.push(c.fd());
                v.extend(c.paste_fd());
            }
        }
        v
    }

    pub fn fd_ready(&mut self, index: usize, text: &Text, win: (f32, f32)) -> bool {
        match index {
            0 => self.events(),
            1 => {
                if let Some(c) = self.clip.as_mut() {
                    c.dispatch();
                }
                false
            }
            _ => match self.clip.as_mut().and_then(Clipboard::paste_ready) {
                Some(t) => {
                    self.pasted(&t, text, win);
                    true
                }
                None => false,
            },
        }
    }

    fn events(&mut self) -> bool {
        let Some((_, rx, r, _)) = &self.link else { return false };
        let mut buf = [0u8; 64];
        while matches!((&*r).read(&mut buf), Ok(1..)) {}
        let evs: Vec<Ev> = rx.try_iter().collect();
        let changed = !evs.is_empty();
        for e in evs {
            match e {
                Ev::List(n, ..) if n != self.asked => {}
                Ev::List(_, items, broken) => {
                    self.items = Some(items);
                    if broken {
                        self.toast.show_for(tr("broken").into(), true, Duration::from_secs(8));
                    }
                }
                Ev::Tools(id, tools) => {
                    if let Some(i) = self.items.iter_mut().flatten().find(|i| i.id == id) {
                        i.tools = Some(tools);
                    }
                }
                Ev::Done(id, r) => self.done(id, r),
            }
        }
        changed
    }

    /// What an own server's row says: what runs now, what is wrong, or its tools.
    fn state(&self, i: &Item) -> (String, bool) {
        if let Some(b) = self.busy.get(&i.id) {
            return (tr(if b.signing { "signing" } else { "testing" }).into(), false);
        }
        if i.own {
            if self.choices.user(&i.id).is_some_and(UserServer::needs_ok) {
                return (tr("waits").into(), false);
            }
            if !i.found {
                return (error_text("not_found").into(), true);
            }
            if let Some(k) = &i.error {
                return (error_text(k).into(), true);
            }
            if i.tools.is_none() {
                return (tr("untested").into(), false);
            }
        }
        (i.tools.as_ref().map(|t| count(t.len())).unwrap_or_default(), false)
    }
}

/// The first sentence or line of a description.
fn first_line(s: &str) -> String {
    let line = s.trim().lines().next().unwrap_or("");
    let end = line.find(". ").map_or(line.len(), |i| i + 1);
    line[..end].chars().filter(|c| !c.is_control()).take(300).collect()
}

/// `notes_list` as a person reads it, for a tool without a title.
fn tool_title(t: &ToolInfo) -> String {
    let s = t.title.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| {
        let mut s = t.name.replace(['_', '-'], " ");
        if let Some(c) = s.get(..1).map(str::to_uppercase) {
            s.replace_range(..1, &c);
        }
        s
    });
    s.chars().filter(|c| !c.is_control()).take(120).collect()
}

impl View {
    pub fn paint_tools(&mut self, cv: &mut Canvas, cols: &mut Cols) {
        if self.tools.item().is_some() {
            let (x, w, y) = cols.at(0);
            let end = self.paint_server(cv, x, w, y);
            return cols.put(0, end);
        }
        let Some(items) = self.tools.items.take() else { return };
        self.paint_servers(cv, cols, &items);
        self.tools.items = Some(items);
    }

    /// A row with a picture before its words; returns where it is.
    #[allow(clippy::too_many_arguments)]
    fn icon_row(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32, key: &'static str, name: &str, title: &str, desc: &str, control: (f32, f32), pos: Pos, hit: Hit) -> layout::Placed {
        let shift = ICON + 12.0;
        // One line each: a list to look through, the rest is a press away.
        let desc = self.text.fit(desc, layout::DESC, lite_ui::Weight::Regular, w - shift - 2.0 * layout::PAD_X - control.0 - layout::GAP);
        let row = Row { title, desc: &desc, control };
        let pos = self.after_title(pos);
        let mut p = layout::place(&self.text, x + shift, y, w - shift, &row, pos, &mut self.lines);
        (p.r.0, p.r.2, p.inner.0, p.inner.2) = (x, w, x, w);
        let (hv, found) = (self.fx.get(hit), self.found_value(key));
        let lines = std::mem::take(&mut self.lines);
        layout::paint_row(cv, &mut self.text, &p, &row, &lines, hv, found);
        self.lines = lines;
        if cv.visible(p.r.0, p.r.1, p.r.2, p.r.3) {
            icon::draw(cv, name, x + layout::PAD_X + ICON / 2.0, p.inner.1 + p.inner.3 / 2.0, ICON, fg());
        }
        p
    }

    fn paint_servers(&mut self, cv: &mut Canvas, cols: &mut Cols, items: &[Item]) {
        // The user's first: they are few, and adding one is not below two dozen apps.
        for own in [true, false] {
            let side = usize::from(!own);
            let n = items.iter().filter(|i| i.own == own).count() + own as usize;
            if n == 0 {
                continue;
            }
            let (x, w, mut y) = cols.at(side);
            let key = if own { "lite.settings.tools.own" } else { "lite.settings.tools.apps" };
            let top = y;
            y = self.heading(cv, x, y, w, key);
            self.mark_row(key, (x, top, w, y - top));
            for (row, (at, it)) in items.iter().enumerate().filter(|(_, i)| i.own == own).enumerate() {
                let (state, bad) = self.tools.state(it);
                // What is wrong comes first; what it is, always.
                let desc = [state.as_str(), it.summary.as_str()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
                let open = Hit::Tools(ToolHit::Open(at));
                let sw = ToolHit::Server(at);
                let p = self.icon_row(cv, x, y, w, "", &it.icon, &it.name, &desc, (SWITCH_W + CHEVRON, SWITCH_H), Pos::of(row, n), open);
                let on = self.tools.choices.is_on(&it.id);
                widgets::switch(cv, p.control.0, p.control.1, self.tools.knob(sw, on));
                let cy = p.control.1 + SWITCH_H / 2.0;
                if bad {
                    icon::draw(cv, "ui/warning", p.control.0 - 16.0, cy, 16.0, lite_core::theme::c("palette.danger"));
                }
                icons::chevron_right(cv, p.control.0 + p.control.2 - 7.0, cy, 16.0, dim());
                self.body_hits.push(((p.control.0 - 8.0, p.r.1, SWITCH_W + 14.0, p.r.3), Hit::Tools(sw)));
                self.body_hits.push((p.r, open));
                y += p.r.3;
            }
            if own {
                let buttons = [("ui/plus", ToolHit::Add), ("ui/clipboard", ToolHit::Paste)];
                y = self.tool_buttons(cv, x, y, w, "lite.settings.tools.add", tr("add"), tr("add.desc"), &buttons, Pos::of(n - 1, n));
            }
            cols.put(side, y);
        }
    }

    /// A row with icon buttons at its end.
    #[allow(clippy::too_many_arguments)]
    fn tool_buttons(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32, key: &'static str, title: &str, desc: &str, b: &[(&str, ToolHit)], pos: Pos) -> f32 {
        let n = b.len() as f32;
        let p = self.row(cv, x, y, w, key, title, desc, (n * BTN + (n - 1.0).max(0.0) * 4.0, BTN), pos, None);
        for (i, (icon, hit)) in b.iter().enumerate() {
            let r = (p.control.0 + i as f32 * (BTN + 4.0), p.control.1, BTN, BTN);
            IconButton::new(icon).color(if *icon == "ui/key" { accent() } else { fg() }).paint(cv, r, self.fx.get(Hit::Tools(*hit)));
            self.body_hits.push((r, Hit::Tools(*hit)));
        }
        y + p.r.3
    }

    /// One server: its switch, what can be done with it, its tools.
    fn paint_server(&mut self, cv: &mut Canvas, x: f32, w: f32, mut y: f32) -> f32 {
        let Some(items) = self.tools.items.take() else { return y };
        let found = items.iter().enumerate().find(|(_, i)| Some(&i.id) == self.tools.open.as_ref());
        let Some((at, it)) = found else {
            self.tools.items = Some(items);
            return y;
        };
        let sw = ToolHit::Server(at);
        let on = self.tools.choices.is_on(&it.id);
        let (state, _) = self.tools.state(it);
        let p = self.row(cv, x, y, w, "", tr("use"), &it.summary, (SWITCH_W, SWITCH_H), if it.own { Pos::First } else { Pos::Only }, Some(Hit::Tools(sw)));
        widgets::switch(cv, p.control.0, p.control.1, self.tools.knob(sw, on));
        self.body_hits.push((p.r, Hit::Tools(sw)));
        y += p.r.3;
        if it.own {
            let user = self.tools.choices.user(&it.id).cloned();
            let busy = self.tools.busy.contains_key(&it.id);
            let mut b = Vec::new();
            if busy {
                b.push(("ui/close", ToolHit::Test));
            } else {
                b.push(("ui/refresh", ToolHit::Test));
                // Its own token is typed in the form; without one it is signed in to.
                if let Some(UserServer { how: How::Remote { token, url, .. }, .. }) = &user {
                    if token.is_empty() && (it.error.as_deref() == Some("sign_in") || it.error.as_deref() == Some("client_id") || signin::access(&it.id, url).is_some()) {
                        b.push(("ui/key", ToolHit::SignIn));
                    }
                }
                b.extend([("ui/pencil", ToolHit::Edit), ("ui/trash", ToolHit::Remove)]);
            }
            let asked = self.tools.choices.used.contains(&it.id);
            let said = self.tools.said.get(&it.id).cloned().unwrap_or_default();
            y = self.tool_buttons(cv, x, y, w, "", &state, &said, &b, if asked { Pos::Middle } else { Pos::Last });
            if asked {
                y = self.tool_buttons(cv, x, y, w, "", tr("agreed"), tr("agreed.desc"), &[("ui/undo", ToolHit::Forget)], Pos::Last);
            }
        }
        let tools = it.tools.as_deref().unwrap_or_default();
        if !tools.is_empty() {
            y = self.heading(cv, x, y + GROUP_GAP, w, "lite.settings.section.tools");
        }
        let allowed = self.tools.choices.allowed.get(&it.id).cloned().unwrap_or_default();
        for (i, t) in tools.iter().enumerate() {
            let hit = ToolHit::Tool(i);
            let kind = match (t.read_only(), it.own) {
                _ if allowed.get(&t.name) == Some(&tool_print(t)) => "allowed",
                (true, true) => "claims",
                (true, false) => "reads",
                (false, _) => "acts",
            };
            let line = first_line(&t.description);
            let desc = if line.is_empty() { tr(kind).to_string() } else { format!("{} · {line}", tr(kind)) };
            let icon = if t.read_only() { "ui/eye" } else { "ui/pencil" };
            let p = self.icon_row(cv, x, y, w, "", icon, &tool_title(t), &desc, (SWITCH_W, SWITCH_H), Pos::of(i, tools.len()), Hit::Tools(hit));
            let on = self.tools.choices.tool_on(&it.id, &t.name);
            widgets::switch(cv, p.control.0, p.control.1, self.tools.knob(hit, on));
            self.body_hits.push((p.r, Hit::Tools(hit)));
            y += p.r.3;
        }
        self.tools.items = Some(items);
        y
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn english() {
        i18n::load("lite-settings", include_str!("../i18n/en.json"));
    }

    fn part(e: &Edit, p: Part) -> usize {
        e.parts.iter().position(|q| *q == p).unwrap()
    }

    fn set(e: &mut Edit, p: Part, v: &str) {
        let i = part(e, p);
        e.form.fields[i].field.set(v);
    }

    #[test]
    fn every_error_has_words() {
        english();
        for k in [
            "not_program", "start", "closed", "timeout", "answered", "protocol", "not_found", "folder", "curl", "too_long", "address", "header", "plain", "approval", "certificate", "no_address", "refused",
            "sign_in", "client_id", "http", "off",
        ] {
            assert!(error_text(k).contains(' '), "{k}: {}", error_text(k));
        }
    }

    #[test]
    fn a_form_gives_back_what_it_was_given() {
        english();
        let f = read(r#"{"mcpServers": {"Files": {"command": "npx", "args": ["-y", "a b"], "env": {"KEY": "v1", "OPEN": "${input:x}"}, "cwd": "/srv"}}}"#).remove(0);
        let mut e = Edit::new(f.server.clone(), &f.missing);
        assert!(e.form.note.contains("OPEN") && e.form.focus() == Some(part(&e, Part::Env("OPEN".into()))));
        set(&mut e, Part::Env("OPEN".into()), "filled");
        set(&mut e, Part::MoreEnv, "A=1 B='x y'");
        let s = e.read().unwrap();
        match &s.how {
            How::Command { command, args, env, dir, .. } => {
                assert_eq!((command.as_str(), args.as_slice(), dir.as_str()), ("npx", &["-y".to_string(), "a b".to_string()][..], "/srv"));
                let get = |k: &str| env.iter().find(|p| p.0 == k).map(|p| p.1.as_str());
                assert_eq!((get("KEY"), get("OPEN"), get("A"), get("B")), (Some("v1"), Some("filled"), Some("1"), Some("x y")));
            }
            _ => panic!(),
        }
        // Emptied: gone. Typed anew: taken apart, never by a shell.
        set(&mut e, Part::Env("KEY".into()), "");
        set(&mut e, Part::Command, "sh -c 'a; b' $HOME");
        let s = e.read().unwrap();
        assert!(s.needs_ok());
        match &s.how {
            How::Command { command, args, env, .. } => {
                assert_eq!((command.as_str(), args.join("|")), ("sh", "-c|a; b|$HOME".to_string()));
                assert!(!env.iter().any(|p| p.0 == "KEY"));
            }
            _ => panic!(),
        }
        set(&mut e, Part::MoreEnv, "no equals");
        assert!(e.read().is_err());
    }

    #[test]
    fn addresses_are_checked_before_they_are_saved() {
        english();
        let f = read("https://example.org/mcp").remove(0);
        let mut e = Edit::new(f.server, &[]);
        assert!(e.read().is_ok_and(|s| !s.needs_ok()));
        let mut with = |url: &str| {
            set(&mut e, Part::Url, url);
            e.read()
        };
        assert_eq!(with("http://93.184.216.34/mcp").err(), Some(error_text("plain")));
        assert_eq!(with("example").err(), Some(error_text("address")));
        assert!(with("http://192.168.1.4:9000/mcp").is_ok_and(|s| s.needs_ok()));
        set(&mut e, Part::MoreHeaders, "X-Key: a: b");
        assert!(matches!(e.read().unwrap().how, How::Remote { headers, .. } if headers == [("X-Key".to_string(), "a: b".to_string())]));
    }

    #[test]
    fn what_is_agreed_to_is_shown_whole() {
        english();
        let how = How::Command { command: "a".into(), args: vec!["x".repeat(300), "\u{202e}b".into()], env: vec![("LD_PRELOAD".into(), "hidden".into())], dir: "/srv".into(), isolated: false };
        let t = exactly(&UserServer::new("n", how));
        assert_eq!(t.matches('x').count(), 300);
        assert!(t.lines().all(|l| l.split(' ').all(|w| w.chars().count() <= 36)));
        assert!(t.contains("LD_PRELOAD") && t.contains("/srv") && !t.contains("hidden") && !t.contains('\u{202e}'), "{t}");
    }

    #[test]
    fn one_word_is_a_program_and_nonsense_is_nothing() {
        assert_eq!(read("my-server")[0].server.command_line(), "my-server");
        assert_eq!((plain_summary("Clock", "Clock: alarms"), plain_summary("Store", "find apps")), ("Alarms".into(), "Find apps".into()));
        assert!(read("{\"a\": 1}").is_empty() && read("").is_empty());
        assert_eq!(first_line("Reads a file. And more.\nx"), "Reads a file.");
        let t = ToolInfo::from_json(serde_json::json!({"name": "notes_list"})).unwrap();
        assert_eq!(tool_title(&t), "Notes list");
    }
}
