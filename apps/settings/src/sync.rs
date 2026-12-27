//! Settings › Sync: settings, themes, AI services and what the browser knows, the same on
//! the user's own computers (docs/sync.md).
//!
//! The page keeps nothing: it shows the state lite-sync writes (`Status`, read again at
//! each `sync status` message) and sends it the messages of docs/messages.md. While sync
//! is off lite-sync does not run and only its switch is here.

use std::collections::BTreeSet;

use lite_core::bus;
use lite_core::theme::{accent, c, dim, fg};
use lite_sync_core::config::{clean_relay, Config, Net};
use lite_sync_core::status::{Computer, Hand, HandTrouble, Pairing, Past, Server, State, Status, Trouble, APP};
use lite_tailscale::tsassist::qr_matrix;
use lite_ui::button::IconButton;
use crate::cols::Cols;
use lite_ui::clipboard::Clipboard;
use lite_ui::dialog::{Confirm, DialogEvent, Prompt};
use lite_ui::feedback::Toast;
use lite_ui::field::{FieldEvent, TextField};
use lite_ui::layout::{Pos, GROUP_GAP, PAD_X};
use lite_ui::tiny_skia::Pixmap;
use lite_ui::{i18n, inside, qr, Canvas, Key, Text, Weight, R};

use crate::{Hit, Switch, View};

/// A point of the page that does something (rows by their place).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum SyncHit {
    Rename,
    Leave,
    Remove(usize),
    /// Show a code here, or enter the one another computer shows.
    Show,
    Enter,
    Copy,
    Yes,
    /// No, or enough of this.
    Stop,
    Net(usize),
    Undo(usize),
    /// A server, by its place.
    Dismiss(usize),
    /// The recovery code: make one, drop it, it is written down, enter one.
    Paper,
    PaperDrop,
    PaperSeen,
    Recover,
    /// The sign-ins: choose, search, a site, all of them, to that computer.
    Hand,
    Find,
    Site(usize),
    Sites,
    Send(usize),
    HandYes,
    HandStop,
}

pub enum Dialog {
    Rename(Prompt),
    Code(Prompt),
    Relay(Prompt),
    Remove(Confirm, String),
    Leave(Confirm),
    Paper(Confirm),
    Recover(Prompt),
    /// The sites chosen, to the computer with this id.
    Send(Confirm, String),
}

const BTN: f32 = 34.0;
const QR_MAX: u32 = 148;
/// Replaced values shown; older ones are further back in lite-sync's own list.
const PAST: usize = 6;
/// Sites shown at once; the search finds the others.
const SITES: usize = 10;
const FIELD: f32 = 34.0;

#[derive(Default)]
pub struct Page {
    pub on: bool,
    pub st: Status,
    pub installed: bool,
    qr: Option<(String, Pixmap)>,
    clip: Option<Clipboard>,
    /// The sites whose sign-ins go to another computer, and the search for one.
    chosen: BTreeSet<String>,
    find: TextField,
    pub dialog: Option<Dialog>,
    pub toast: Toast,
}

fn tr(key: &str) -> &'static str {
    i18n::tn("lite.settings.sync", key)
}

fn installed() -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(APP).is_file()))
}

/// What a switch of the page syncs.
pub fn item_of(s: Switch) -> Option<&'static str> {
    Some(match s {
        Switch::SyncSettings => "settings",
        Switch::SyncThemes => "themes",
        Switch::SyncAi => "ai",
        Switch::SyncKeys => "ai-keys",
        Switch::SyncBookmarks => "bookmarks",
        Switch::SyncHistory => "history",
        Switch::SyncPasswords => "passwords",
        _ => return None,
    })
}

impl Page {
    /// The page comes on screen.
    pub fn show(&mut self) {
        self.installed = installed();
        self.read();
        if self.on && Status::load().is_none() {
            // It is on and does not run: it was installed, or stopped, since.
            bus::send_or_start(APP, "on");
        }
    }

    /// How it stands, for the Overview.
    pub fn in_a_line(&self) -> String {
        if !self.on {
            return i18n::t("settings.manifest.off").to_string();
        }
        match self.st.computers.iter().max_by_key(|c| c.last) {
            Some(pc) => format!("{} · {}", pc.name, state_of(pc)),
            None => self.st.name.clone(),
        }
    }

    /// The page went off screen. A code nobody sees is no code.
    pub fn hidden(&mut self) {
        self.dialog = None;
        self.clip = None;
        if self.st.pairing != Pairing::None {
            bus::send(APP, "pair-stop");
        }
        // Nor is a list of sites, or an answer nobody can give any more.
        if self.st.hand != Hand::None {
            bus::send(APP, "hand-stop");
        }
        if !self.st.paper.code.is_empty() {
            bus::send(APP, "paper-seen");
        }
        self.chosen.clear();
        self.find.wipe();
    }

    /// Reads the state again (`sync status`).
    pub fn read(&mut self) {
        let st = Status::load();
        self.st = match st {
            Some(st) => {
                self.on = true;
                st
            }
            // Off, or just starting: what is kept.
            None => {
                let c = Config::load(&lite_core::settings::config_dir().join("sync.json"));
                self.on = c.on && self.installed;
                Status { name: c.shown_name(), items: c.items.into_iter().collect(), net: c.net, relay: c.relay, ..Status::default() }
            }
        };
        if let Pairing::Done { name } = &self.st.pairing {
            self.toast.show(i18n::tf("lite.settings.sync.paired", &[("name", name)]), false);
            bus::send(APP, "pair-stop");
        }
        if self.st.pairing == Pairing::Recovered {
            self.toast.show(tr("recovered").into(), false);
            bus::send(APP, "pair-stop");
        }
        let done = match &self.st.hand {
            Hand::Sent { to, count } => Some(("lite.settings.sync.hand.sent", to, count)),
            Hand::Taken { from, count } => Some(("lite.settings.sync.hand.taken", from, count)),
            _ => None,
        };
        if let Some((key, name, count)) = done {
            self.toast.show(i18n::tf(key, &[("name", name), ("count", &count.to_string())]), false);
            bus::send(APP, "hand-stop");
        }
        if !matches!(self.st.hand, Hand::Sites { .. }) {
            self.chosen.clear();
            self.find.wipe();
            self.find.focused = false;
        }
        match &self.st.pairing {
            Pairing::Code { link, .. } => {
                if self.qr.as_ref().is_none_or(|(l, _)| l != link) {
                    self.qr = qr_matrix(link).and_then(|m| qr::pixmap(m.width, &m.dark, QR_MAX)).map(|pm| (link.clone(), pm));
                }
            }
            _ => self.qr = None,
        }
    }

    pub fn is_on(&self, s: Switch) -> bool {
        item_of(s).map_or(self.on, |item| self.st.items.iter().any(|i| i == item))
    }

    pub fn toggle(&mut self, s: Switch) {
        let on = !self.is_on(s);
        let Some(item) = item_of(s) else {
            if on {
                // Starts it: from here on it runs, and tells when it is up.
                bus::send_or_start(APP, "on");
            } else {
                bus::send(APP, "off");
            }
            self.on = on && self.installed;
            return;
        };
        bus::send(APP, &format!("item {item} {}", on as u8));
        // At once; its answer follows.
        self.st.items.retain(|i| i != item);
        if on {
            self.st.items.push(item.into());
        }
    }

    pub fn click(&mut self, h: SyncHit, text: &Text, win: (f32, f32)) {
        let (ok, cancel) = (i18n::t("common.ok"), i18n::t("common.cancel"));
        let ask = |msg: &str, value: &str, max: usize| {
            let mut p = Prompt::new(msg.into(), value, ok, cancel);
            p.field.max_len = max;
            p.layout(text, win.0, win.1);
            p
        };
        match h {
            SyncHit::Rename => self.dialog = Some(Dialog::Rename(ask(tr("name"), &self.st.name, lite_sync_core::config::NAME_MAX))),
            SyncHit::Enter => self.dialog = Some(Dialog::Code(ask(tr("enter"), "", 600))),
            SyncHit::Leave => {
                let mut c = Confirm::new(tr("leave.ask").into(), tr("leave"), cancel, true);
                c.layout(text, win.0, win.1);
                self.dialog = Some(Dialog::Leave(c));
            }
            SyncHit::Remove(i) => {
                if let Some(pc) = self.st.computers.get(i) {
                    let mut c = Confirm::new(i18n::tf("lite.settings.sync.remove.ask", &[("name", &pc.name)]), tr("remove"), cancel, true);
                    c.layout(text, win.0, win.1);
                    self.dialog = Some(Dialog::Remove(c, pc.id.clone()));
                }
            }
            SyncHit::Show => {
                bus::send(APP, "pair");
            }
            SyncHit::Yes => {
                bus::send(APP, "yes");
            }
            SyncHit::Stop => {
                bus::send(APP, if matches!(self.st.pairing, Pairing::Compare { .. }) { "no" } else { "pair-stop" });
            }
            SyncHit::Copy => {
                if let Pairing::Code { link, .. } = &self.st.pairing {
                    let link = link.clone();
                    if self.clip.is_none() {
                        self.clip = Clipboard::connect();
                    }
                    let done = self.clip.as_mut().map(|c| c.set(link)).is_some();
                    self.toast.show(i18n::t(if done { "settings.remote.linkCopied" } else { "settings.remote.copyFailed" }).into(), !done);
                }
            }
            SyncHit::Net(i) => match Net::ALL[i] {
                Net::Own => self.dialog = Some(Dialog::Relay(ask(tr("relay.ask"), &self.st.relay, 250))),
                n => {
                    bus::send(APP, &format!("net {}", n.id()));
                }
            },
            SyncHit::Dismiss(i) => {
                if let Some(s) = self.st.servers.get(i) {
                    let mut c = Confirm::new(i18n::tf("lite.settings.sync.server.ask", &[("name", &s.name)]), tr("remove"), cancel, true);
                    c.layout(text, win.0, win.1);
                    self.dialog = Some(Dialog::Remove(c, s.id.clone()));
                }
            }
            SyncHit::Paper if self.st.paper.made == 0 => {
                bus::send(APP, "paper");
            }
            SyncHit::Paper => {
                let mut c = Confirm::new(tr("paper.ask").into(), ok, cancel, true);
                c.layout(text, win.0, win.1);
                self.dialog = Some(Dialog::Paper(c));
            }
            SyncHit::PaperDrop => {
                bus::send(APP, "paper-drop");
            }
            SyncHit::PaperSeen => {
                bus::send(APP, "paper-seen");
            }
            SyncHit::Recover => self.dialog = Some(Dialog::Recover(ask(tr("recover.enter"), "", 1200))),
            SyncHit::Hand => {
                bus::send(APP, "hand-sites");
            }
            SyncHit::Find => self.find.focused = true,
            SyncHit::Site(i) => {
                if let Hand::Sites { sites } = &self.st.hand {
                    if let Some(s) = sites.get(i).filter(|s| !self.chosen.remove(*s)) {
                        self.chosen.insert(s.clone());
                    }
                }
            }
            SyncHit::Sites => {
                let found = self.found();
                if let Hand::Sites { sites } = &self.st.hand {
                    let found: Vec<String> = found.into_iter().map(|i| sites[i].clone()).collect();
                    if found.iter().all(|s| self.chosen.contains(s)) {
                        found.iter().for_each(|s| {
                            self.chosen.remove(s);
                        });
                    } else {
                        self.chosen.extend(found);
                    }
                }
            }
            SyncHit::Send(i) => {
                if let Some(pc) = self.st.computers.get(i).filter(|_| !self.chosen.is_empty()) {
                    let msg = i18n::tf("lite.settings.sync.hand.ask", &[("name", &pc.name), ("count", &self.chosen.len().to_string())]);
                    let mut c = Confirm::new(msg, tr("hand.send"), cancel, false);
                    c.layout(text, win.0, win.1);
                    self.dialog = Some(Dialog::Send(c, pc.id.clone()));
                }
            }
            SyncHit::HandYes => {
                bus::send(APP, "hand-yes");
            }
            SyncHit::HandStop => {
                let asked = matches!(self.st.hand, Hand::Ask { said: false, .. });
                bus::send(APP, if asked { "hand-no" } else { "hand-stop" });
            }
            SyncHit::Undo(i) => {
                if let Some(p) = self.st.past.get(i) {
                    bus::send(APP, &format!("undo {}", p.n));
                }
            }
        }
    }

    /// The sites the search finds, by their place.
    fn found(&self) -> Vec<usize> {
        let Hand::Sites { sites } = &self.st.hand else { return Vec::new() };
        let q = self.find.text().trim().to_lowercase();
        sites.iter().enumerate().filter(|(_, s)| s.contains(&q)).map(|(i, _)| i).collect()
    }

    // ---------- dialogs ----------

    fn dialog_event(&mut self, e: DialogEvent) {
        match e {
            DialogEvent::Cancel => self.dialog = None,
            DialogEvent::Submit => {
                match self.dialog.take() {
                    Some(Dialog::Rename(p)) => bus::send(APP, &format!("name {}", p.value().trim())),
                    Some(Dialog::Code(p)) => !p.value().trim().is_empty() && bus::send(APP, &format!("join {}", p.value().trim())),
                    Some(Dialog::Relay(p)) => match clean_relay(p.value()) {
                        Some(r) => bus::send(APP, &format!("net own {r}")),
                        None => {
                            self.toast.show(tr("relay.bad").into(), true);
                            false
                        }
                    },
                    Some(Dialog::Remove(_, id)) => bus::send(APP, &format!("remove {id}")),
                    Some(Dialog::Leave(_)) => bus::send(APP, "leave"),
                    Some(Dialog::Paper(_)) => bus::send(APP, "paper"),
                    Some(Dialog::Recover(p)) => !p.value().trim().is_empty() && bus::send(APP, &format!("recover {}", p.value().trim())),
                    Some(Dialog::Send(_, id)) => {
                        let sites: Vec<String> = std::mem::take(&mut self.chosen).into_iter().collect();
                        bus::send(APP, &format!("hand {id} {}", sites.join(" ")))
                    }
                    None => false,
                };
            }
            _ => {}
        }
    }

    pub fn key(&mut self, k: Key) -> bool {
        use lite_ui::keys::code::{ENTER, ESC};
        let e = match &mut self.dialog {
            Some(Dialog::Rename(p) | Dialog::Code(p) | Dialog::Relay(p) | Dialog::Recover(p)) => {
                // A code is pasted more often than typed.
                if k.ctrl && k.letter == Some('v') {
                    if self.clip.is_none() {
                        self.clip = Clipboard::connect();
                    }
                    if let Some(t) = self.clip.as_mut().and_then(Clipboard::request) {
                        p.field.insert(t.trim());
                    }
                    return true;
                }
                p.key(k)
            }
            Some(_) => match k.code {
                ESC => DialogEvent::Cancel,
                ENTER => DialogEvent::Submit,
                _ => DialogEvent::None,
            },
            None if self.find.focused => {
                if k.code == ESC {
                    self.find.focused = false;
                    return true;
                }
                return self.find.key(k) != FieldEvent::Ignored;
            }
            None => return false,
        };
        self.dialog_event(e);
        true
    }

    pub fn dialog_press(&mut self, text: &Text, x: f32, y: f32) {
        let e = match &mut self.dialog {
            Some(Dialog::Rename(p) | Dialog::Code(p) | Dialog::Relay(p) | Dialog::Recover(p)) => p.press(text, x, y),
            Some(Dialog::Remove(c, _) | Dialog::Leave(c) | Dialog::Paper(c) | Dialog::Send(c, _)) => {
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
        self.dialog_event(e);
    }

    pub fn paint_dialog(&mut self, cv: &mut Canvas, text: &mut Text, w: f32, h: f32, hover: [f32; 2]) {
        let win = (0.0, 0.0, w, h);
        match &mut self.dialog {
            Some(Dialog::Rename(p) | Dialog::Code(p) | Dialog::Relay(p) | Dialog::Recover(p)) => {
                p.layout(text, w, h);
                p.paint(cv, text, win, hover);
            }
            Some(Dialog::Remove(c, _) | Dialog::Leave(c) | Dialog::Paper(c) | Dialog::Send(c, _)) => {
                c.layout(text, w, h);
                c.paint(cv, text, win, hover);
            }
            None => {}
        }
    }

    pub fn dialog_buttons(&self) -> Option<[R; 2]> {
        match self.dialog.as_ref()? {
            Dialog::Rename(p) | Dialog::Code(p) | Dialog::Relay(p) | Dialog::Recover(p) => Some([p.cancel_r, p.ok_r]),
            Dialog::Remove(c, _) | Dialog::Leave(c) | Dialog::Paper(c) | Dialog::Send(c, _) => Some([c.cancel_r, c.ok_r]),
        }
    }

    // ---------- clipboard ----------

    pub fn fds(&self) -> Vec<std::os::fd::BorrowedFd<'_>> {
        let Some(c) = &self.clip else { return Vec::new() };
        std::iter::once(c.fd()).chain(c.paste_fd()).collect()
    }

    pub fn fd_ready(&mut self, index: usize) -> bool {
        let Some(clip) = self.clip.as_mut() else { return false };
        if index == 0 {
            clip.dispatch();
            return false;
        }
        let Some(t) = clip.paste_ready() else { return false };
        match &mut self.dialog {
            Some(Dialog::Rename(p) | Dialog::Code(p) | Dialog::Relay(p) | Dialog::Recover(p)) => p.field.insert(t.trim()),
            _ => false,
        }
    }
}

/// `14:05`, or `Dec 3, 14:05` of another day, in the machine's time.
fn when(ms: u64) -> String {
    let local = |s: u64| {
        // SAFETY: localtime_r fills `tm`, plain numbers.
        unsafe {
            let mut tm: libc::tm = std::mem::zeroed();
            libc::localtime_r(&(s as _), &mut tm);
            tm
        }
    };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (t, n) = (local(ms / 1000), local(now));
    let clock = format!("{:02}:{:02}", t.tm_hour, t.tm_min);
    if (t.tm_year, t.tm_yday) == (n.tm_year, n.tm_yday) {
        return clock;
    }
    format!("{:04}-{:02}-{:02} {clock}", t.tm_year + 1900, t.tm_mon + 1, t.tm_mday)
}

fn trouble(t: Trouble) -> &'static str {
    tr(match t {
        Trouble::Unfound => "failed.unfound",
        Trouble::Code => "failed.code",
        Trouble::Refused => "failed.refused",
        Trouble::Expired => "failed.expired",
        Trouble::Groups => "failed.groups",
        Trouble::Removed => "failed.removed",
        Trouble::Lost => "failed.lost",
    })
}

/// How things are with a computer.
fn state_of(pc: &Computer) -> String {
    match pc.state {
        State::Busy => tr("state.busy").into(),
        State::Refused => tr("state.refused").into(),
        State::Synced => i18n::tf(if pc.relayed { "lite.settings.sync.state.relayed" } else { "lite.settings.sync.state.synced" }, &[("time", &when(pc.last))]),
        State::Away if pc.last == 0 => tr("state.never").into(),
        State::Away => i18n::tf("lite.settings.sync.state.away", &[("time", &when(pc.last))]),
    }
}

/// `1.2 GB`, `340 MB`.
fn size(n: u64) -> String {
    match n {
        n if n >= 1 << 30 => format!("{:.1} GB", n as f64 / (1u64 << 30) as f64),
        n if n >= 1 << 20 => format!("{} MB", n >> 20),
        n => format!("{} KB", n.div_ceil(1024)),
    }
}

/// How things are with a server.
fn server_state(s: &Server) -> String {
    let mut lines = vec![match s.state {
        State::Refused => tr("server.refused").to_string(),
        state => state_of(&Computer { state, last: s.last, ..Computer::default() }),
    }];
    if s.full {
        lines.push(tr("server.full").into());
    }
    if s.limit > 0 {
        lines.push(i18n::tf("lite.settings.sync.server.room", &[("used", &size(s.used)), ("limit", &size(s.limit)), ("days", &s.days.to_string())]));
    }
    if !s.public.is_empty() {
        lines.push(i18n::tf("lite.settings.sync.server.public", &[("address", &s.public.join(", "))]));
    }
    lines.join("\n")
}

fn hand_trouble(t: HandTrouble) -> &'static str {
    tr(match t {
        HandTrouble::Away => "hand.away",
        HandTrouble::Relayed => "hand.relayed",
        HandTrouble::Refused => "failed.refused",
        HandTrouble::Empty => "hand.empty",
        HandTrouble::Failed => "failed.lost",
    })
}

/// The name of a setting as its own page has it; theme keys as they are written.
fn key_name(k: &str) -> &str {
    i18n::t(match k {
        "dock" => "lite.settings.show_dock",
        "intellihide" => "lite.settings.intellihide",
        "wallpaper" => "settings.appearance.background.heading",
        "pinned" => "lite.settings.dock_apps",
        "windows" => "settings.desktop.layout",
        "gap" => "settings.desktop.gap",
        "window_menu" => "hud.windowMenu",
        "clipboard" => "hud.clipboardHistory",
        "input.tap" => "settings.pointer.tapToClick",
        "input.touchpad_natural" | "input.mouse_natural" => "settings.pointer.naturalScroll",
        "input.typing" => "settings.pointer.disableWhileTyping",
        "input.left_handed" => "settings.pointer.leftHanded",
        "input.delay" => "settings.keyboard.repeatDelay",
        "input.rate" => "settings.keyboard.repeatRate",
        "language" => "settings.system.interfaceLanguage",
        "extends" => "settings.appearance.theme",
        k => return k,
    })
}

fn past_title(p: &Past) -> String {
    let theme = i18n::t("settings.appearance.theme");
    let keys: Vec<&str> = p.keys.iter().take(4).map(|k| key_name(k)).collect();
    let more = if p.keys.len() > 4 { "…" } else { "" };
    match (p.item.as_str(), p.name.as_str()) {
        ("themes", n) if p.gone => i18n::tf("lite.settings.sync.past.gone", &[("name", n)]),
        ("ai", _) => tr("ai").into(),
        ("ai-keys", _) => tr("keys").into(),
        ("bookmarks", _) => format!("{} ({})", tr("bookmarks"), p.keys.len()),
        ("passwords", _) => format!("{} ({})", tr("passwords"), p.keys.len()),
        ("themes", "") => format!("{theme}: {}{more}", keys.join(", ")),
        ("themes", n) => format!("{n}: {}{more}", keys.join(", ")),
        _ => format!("{}{more}", keys.join(", ")),
    }
}

impl View {
    /// A row with icon buttons at its end; returns where it ends.
    #[allow(clippy::too_many_arguments)]
    fn buttons_row(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32, key: &'static str, title: &str, desc: &str, b: &[(&str, SyncHit)], pos: Pos) -> f32 {
        let n = b.len() as f32;
        let p = self.row(cv, x, y, w, key, title, desc, (n * BTN + (n - 1.0) * 4.0, BTN), pos, None);
        for (i, (icon, hit)) in b.iter().enumerate() {
            let r = (p.control.0 + i as f32 * (BTN + 4.0), p.control.1, BTN, BTN);
            IconButton::new(icon).color(fg()).paint(cv, r, self.fx.get(Hit::Sync(*hit)));
            self.body_hits.push((r, Hit::Sync(*hit)));
        }
        y + p.r.3
    }

    pub fn paint_sync(&mut self, cv: &mut Canvas, cols: &mut Cols) {
        let (x, w, mut y) = cols.at(0);
        if !self.sync.installed {
            let end = self.info_row(cv, x, y, w, "lite.settings.sync.on", tr("on"), tr("missing"), Pos::Only);
            return cols.put(0, end);
        }
        let on = self.sync.on;
        y = self.switch_row(cv, x, y, w, "lite.settings.sync.on", tr("on.desc"), Switch::Sync, if on { Pos::First } else { Pos::Only });
        if !on {
            return cols.put(0, y);
        }
        let st = self.sync.st.clone();
        let (mine, both) = ([("ui/pencil", SyncHit::Rename)], [("ui/pencil", SyncHit::Rename), ("ui/unlink", SyncHit::Leave)]);
        y = self.buttons_row(cv, x, y, w, "lite.settings.sync.name", tr("name"), &st.name, if st.computers.is_empty() && st.servers.is_empty() { &mine } else { &both }, Pos::Last) + GROUP_GAP;

        y = self.heading(cv, x, y, w, "lite.settings.sync.computers");
        let n = st.computers.len() + 1;
        for (i, pc) in st.computers.iter().enumerate() {
            y = self.buttons_row(cv, x, y, w, "lite.settings.sync.computers", &pc.name, &state_of(pc), &[("ui/trash", SyncHit::Remove(i))], Pos::of(i, n));
        }
        y = self.pairing_row(cv, x, y, w, &st.pairing, Pos::of(n - 1, n)) + GROUP_GAP;

        if !st.servers.is_empty() || !st.paper.code.is_empty() {
            y = self.heading(cv, x, y, w, "lite.settings.sync.servers");
            for (i, s) in st.servers.iter().enumerate() {
                y = self.buttons_row(cv, x, y, w, "lite.settings.sync.servers", &s.name, &server_state(s), &[("ui/trash", SyncHit::Dismiss(i))], Pos::of(i, st.servers.len() + 1));
            }
            y = self.paper_row(cv, x, y, w, &st, Pos::Last) + GROUP_GAP;
        }

        cols.next(0, y);
        let (x, w, mut y) = cols.at(1);
        y = self.heading(cv, x, y, w, "lite.settings.sync.what");
        y = self.switch_row(cv, x, y, w, "lite.settings.sync.settings", tr("settings.desc"), Switch::SyncSettings, Pos::First);
        y = self.switch_row(cv, x, y, w, "lite.settings.sync.themes", tr("themes.desc"), Switch::SyncThemes, Pos::Middle);
        y = self.switch_row(cv, x, y, w, "lite.settings.sync.ai", tr("ai.desc"), Switch::SyncAi, Pos::Middle);
        y = self.switch_row(cv, x, y, w, "lite.settings.sync.keys", tr("keys.desc"), Switch::SyncKeys, Pos::Last) + GROUP_GAP;

        y = self.heading(cv, x, y, w, "lite.settings.sync.browser");
        y = self.switch_row(cv, x, y, w, "lite.settings.sync.bookmarks", "", Switch::SyncBookmarks, Pos::First);
        y = self.switch_row(cv, x, y, w, "lite.settings.sync.history", tr("history.desc"), Switch::SyncHistory, Pos::Middle);
        y = self.switch_row(cv, x, y, w, "lite.settings.sync.passwords", tr("passwords.desc"), Switch::SyncPasswords, Pos::Middle);
        y = self.hand_rows(cv, x, y, w, &st) + GROUP_GAP;

        cols.next(1, y);
        let (x, w, mut y) = cols.at(0);
        y = self.heading(cv, x, y, w, "lite.settings.sync.way");
        for (i, net) in Net::ALL.into_iter().enumerate() {
            let (key, desc) = match net {
                Net::Local => ("lite.settings.sync.net.local", tr("net.local.desc").to_string()),
                Net::Public => ("lite.settings.sync.net.public", tr("net.public.desc").to_string()),
                Net::Own if st.relay.is_empty() => ("lite.settings.sync.net.own", tr("net.own.desc").to_string()),
                Net::Own => ("lite.settings.sync.net.own", format!("{}\n{}", st.relay, tr("net.own.desc"))),
            };
            let hit = Hit::Sync(SyncHit::Net(i));
            let down = net == st.net && st.relay_down;
            let desc = if down { format!("{}\n{desc}", tr("net.down")) } else { desc };
            let p = self.row(cv, x, y, w, key, i18n::t(key), &desc, (22.0, 22.0), Pos::of(i, Net::ALL.len()), Some(hit));
            let (cx, cy) = (p.control.0 + 11.0, p.control.1 + 11.0);
            lite_ui::field::round_check(cv, cx, cy, 20.0, net == st.net, None, 1.5, self.fx.get(hit));
            self.body_hits.push((p.r, hit));
            y += p.r.3;
        }

        cols.put(0, y);
        if !st.past.is_empty() {
            let (x, w, mut y) = cols.at(1);
            y = self.heading(cv, x, y, w, "lite.settings.sync.past");
            let n = st.past.len().min(PAST);
            for (i, p) in st.past.iter().take(n).enumerate() {
                y = self.buttons_row(cv, x, y, w, "lite.settings.sync.past", &past_title(p), &format!("{} · {}", p.from, when(p.at)), &[("ui/undo", SyncHit::Undo(i))], Pos::of(i, n));
            }
            cols.put(1, y);
        }
    }

    /// The recovery code: make one, or read the one just made.
    fn paper_row(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32, st: &Status, pos: Pos) -> f32 {
        const KEY: &str = "lite.settings.sync.paper";
        let code = &st.paper.code;
        if code.is_empty() {
            let made = st.paper.made > 0;
            let desc = if made { i18n::tf("lite.settings.sync.paper.made", &[("time", &when(st.paper.made))]) } else { tr("paper.desc").to_string() };
            let all = [("ui/key", SyncHit::Paper), ("ui/trash", SyncHit::PaperDrop)];
            return self.buttons_row(cv, x, y, w, KEY, tr("paper"), &desc, &all[..if made { 2 } else { 1 }], pos);
        }
        let inner = w - 2.0 * PAD_X;
        // Groups of four, as many on a line as fit: it is copied by hand.
        let groups: Vec<&str> = code.split('-').collect();
        let step = self.text.width("0000", 22.0, Weight::Mono) + 16.0;
        let per = (((inner - BTN) / step) as usize).clamp(1, groups.len());
        let p = self.row(cv, x, y, w, KEY, tr("paper"), tr("paper.write"), (inner, groups.len().div_ceil(per) as f32 * 30.0 + 6.0), pos, None);
        let r = p.control;
        for (i, g) in groups.iter().enumerate() {
            self.text.draw(cv, g, r.0 + (i % per) as f32 * step, r.1 + 26.0 + (i / per) as f32 * 30.0, 22.0, Weight::Mono, fg());
        }
        let b = (r.0 + r.2 - BTN, r.1 + 2.0, BTN, BTN);
        IconButton::new("ui/check").accent().paint(cv, b, self.fx.get(Hit::Sync(SyncHit::PaperSeen)));
        self.body_hits.push((b, Hit::Sync(SyncHit::PaperSeen)));
        y + p.r.3
    }

    /// The sign-ins: what to send and to whom, or what another computer offers.
    fn hand_rows(&mut self, cv: &mut Canvas, x: f32, mut y: f32, w: f32, st: &Status) -> f32 {
        const KEY: &str = "lite.settings.sync.hand";
        let stop = ("ui/close", SyncHit::HandStop);
        match &st.hand {
            Hand::None | Hand::Sent { .. } | Hand::Taken { .. } => {
                let b = [("ui/send", SyncHit::Hand)];
                self.buttons_row(cv, x, y, w, KEY, tr("hand"), tr("hand.desc"), &b[..usize::from(!st.computers.is_empty())], Pos::Last)
            }
            Hand::Waiting { to } => self.buttons_row(cv, x, y, w, KEY, &i18n::tf("lite.settings.sync.hand.wait", &[("name", to)]), "", &[stop], Pos::Last),
            Hand::Failed { why } => self.buttons_row(cv, x, y, w, KEY, tr("hand.failed"), hand_trouble(*why), &[stop], Pos::Last),
            Hand::Ask { from, sites, count, said, open, never } => {
                let title = i18n::tf("lite.settings.sync.hand.offer", &[("name", from), ("count", &count.to_string())]);
                let more = if sites.len() > 8 { " …" } else { "" };
                let what = format!("{}{more}\n{}", sites.iter().take(8).map(String::as_str).collect::<Vec<_>>().join(", "), tr("hand.offer.desc"));
                let desc = match (said, open, never) {
                    (false, ..) => what.as_str(),
                    (_, true, _) => tr("hand.close"),
                    (_, _, true) => tr("hand.open"),
                    _ => "",
                };
                let all = [stop, ("ui/check", SyncHit::HandYes)];
                self.buttons_row(cv, x, y, w, KEY, &title, desc, &all[..if *said { 1 } else { 2 }], Pos::Last)
            }
            Hand::Sites { sites } => {
                let found = self.sync.found();
                let shown = found.len().min(SITES);
                let n = self.sync.chosen.len();
                y = self.buttons_row(cv, x, y, w, KEY, tr("hand.choose"), &i18n::tf("lite.settings.sync.hand.chosen", &[("count", &n.to_string()), ("all", &sites.len().to_string())]), &[("ui/check", SyncHit::Sites), stop], Pos::Middle);
                let inner = w - 2.0 * PAD_X;
                let p = self.row(cv, x, y, w, KEY, "", "", (inner, FIELD), Pos::Middle, None);
                self.sync.find.paint(cv, &mut self.text, p.control, 14.0, i18n::t("common.search"));
                self.body_hits.push((p.control, Hit::Sync(SyncHit::Find)));
                y += p.r.3;
                for i in found.iter().copied().take(shown) {
                    let hit = Hit::Sync(SyncHit::Site(i));
                    let p = self.row(cv, x, y, w, KEY, &sites[i], "", (22.0, 22.0), Pos::Middle, Some(hit));
                    lite_ui::field::round_check(cv, p.control.0 + 11.0, p.control.1 + 11.0, 20.0, self.sync.chosen.contains(&sites[i]), None, 1.5, self.fx.get(hit));
                    self.body_hits.push((p.r, hit));
                    y += p.r.3;
                }
                if found.len() > shown {
                    y = self.info_row(cv, x, y, w, KEY, "", &i18n::tf("lite.settings.sync.hand.more", &[("count", &(found.len() - shown).to_string())]), Pos::Middle);
                }
                let all = st.computers.len();
                for (i, pc) in st.computers.iter().enumerate() {
                    let b = [("ui/send", SyncHit::Send(i))];
                    y = self.buttons_row(cv, x, y, w, KEY, &i18n::tf("lite.settings.sync.hand.to", &[("name", &pc.name)]), &state_of(pc), &b[..usize::from(n > 0)], Pos::of(i + 1, all + 1));
                }
                y
            }
        }
    }

    /// "Add a computer", or where the pairing under way stands.
    fn pairing_row(&mut self, cv: &mut Canvas, x: f32, y: f32, w: f32, p: &Pairing, pos: Pos) -> f32 {
        const KEY: &str = "lite.settings.sync.add";
        let stop = ("ui/close", SyncHit::Stop);
        match p {
            Pairing::None | Pairing::Done { .. } | Pairing::Recovered => {
                // The recovery code is for a computer that has nobody.
                let all = [("ui/plus", SyncHit::Show), ("ui/keyboard", SyncHit::Enter), ("ui/key", SyncHit::Recover)];
                let alone = self.sync.st.computers.is_empty() && self.sync.st.servers.is_empty();
                self.buttons_row(cv, x, y, w, KEY, tr("add"), tr(if alone { "add.alone" } else { "add.desc" }), &all[..if alone { 3 } else { 2 }], pos)
            }
            Pairing::Joining => self.buttons_row(cv, x, y, w, KEY, tr("joining"), "", &[stop], pos),
            Pairing::Failed { why } => self.buttons_row(cv, x, y, w, KEY, tr("failed"), trouble(*why), &[stop], pos),
            Pairing::Compare { name, number, said, server } => {
                let title = i18n::tf(if *said { "lite.settings.sync.compare.wait" } else { "lite.settings.sync.compare" }, &[("name", name)]);
                let desc = match (said, server) {
                    (true, _) => String::new(),
                    (_, true) => format!("{}\n{}", tr("compare.server"), tr("compare.desc")),
                    _ => tr("compare.desc").to_string(),
                };
                let shown = format!("{} {}", &number[..number.len().min(3)], &number[number.len().min(3)..]);
                let inner = w - 2.0 * PAD_X;
                // The number under the question, large: it is read across a room.
                let p = self.row(cv, x, y, w, KEY, &title, &desc, (inner, 48.0), pos, None);
                let r = p.control;
                self.text.draw(cv, &shown, r.0, r.1 + 36.0, 32.0, Weight::Medium, accent());
                let mut bx = r.0 + r.2 - BTN;
                let all = [("ui/close", SyncHit::Stop), ("ui/check", SyncHit::Yes)];
                for (icon, hit) in &all[..if *said { 1 } else { 2 }] {
                    let b = (bx, r.1 + 7.0, BTN, BTN);
                    let look = IconButton::new(icon);
                    let look = if *hit == SyncHit::Yes { look.accent() } else { look.fill(c("panel.button")) };
                    look.paint(cv, b, self.fx.get(Hit::Sync(*hit)));
                    self.body_hits.push((b, Hit::Sync(*hit)));
                    bx -= BTN + 8.0;
                }
                y + p.r.3
            }
            Pairing::Code { code, until, .. } => {
                let side = self.sync.qr.as_ref().map_or(QR_MAX as f32, |(_, pm)| pm.width() as f32);
                let inner = w - 2.0 * PAD_X;
                let p = self.row(cv, x, y, w, KEY, tr("code"), &i18n::tf("lite.settings.sync.code.desc", &[("time", &when(*until))]), (inner, side + 6.0), pos, None);
                let r = p.control;
                if let Some((_, pm)) = &self.sync.qr {
                    qr::paint(cv, pm.as_ref(), r.0, r.1 + 2.0);
                }
                let tx = r.0 + side + 18.0;
                let tw = (r.0 + r.2 - tx).max(60.0);
                // As large as it fits: in a narrow window the three groups are lines.
                let whole = self.text.width(code, 24.0, Weight::Mono) <= tw;
                let mut cy = r.1 + 30.0;
                if whole {
                    self.text.draw(cv, code, tx, cy, 24.0, Weight::Mono, fg());
                } else {
                    for part in code.split('-') {
                        self.text.draw(cv, part, tx, cy, 22.0, Weight::Mono, fg());
                        cy += 28.0;
                    }
                    cy -= 28.0;
                }
                for (i, (icon, hit)) in [("ui/copy", SyncHit::Copy), stop].into_iter().enumerate() {
                    let b = (tx - 6.0 + i as f32 * (BTN + 4.0), cy + 14.0, BTN, BTN);
                    IconButton::new(icon).color(dim()).paint(cv, b, self.fx.get(Hit::Sync(hit)));
                    self.body_hits.push((b, Hit::Sync(hit)));
                }
                y + p.r.3
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // That every setting that syncs has its name here is a test of apps/sync.
    #[test]
    fn everything_the_service_says_has_words() {
        i18n::load("lite-settings", include_str!("../i18n/en.json"));
        for t in [Trouble::Unfound, Trouble::Code, Trouble::Refused, Trouble::Expired, Trouble::Groups, Trouble::Removed, Trouble::Lost] {
            assert!(trouble(t).contains(' '), "{t:?}");
        }
        for state in [State::Away, State::Busy, State::Synced, State::Refused] {
            for last in [0, 1] {
                assert!(!state_of(&Computer { state, last, ..Computer::default() }).contains("lite."));
            }
        }
        for t in [HandTrouble::Away, HandTrouble::Relayed, HandTrouble::Refused, HandTrouble::Empty, HandTrouble::Failed] {
            assert!(hand_trouble(t).contains(' '), "{t:?}");
        }
        let s = Server { state: State::Synced, last: 1, used: 3 << 20, limit: 2 << 30, days: 30, full: true, public: vec!["sync.example.org:7685".into()], ..Server::default() };
        assert_eq!(server_state(&s).lines().count(), 4);
        assert!(server_state(&s).contains("3 MB") && server_state(&s).contains("2.0 GB"));
        // Of the browser's: how many, never which.
        let p = Past { item: "passwords".into(), keys: vec![String::new(); 2], ..Past::default() };
        assert_eq!(past_title(&p), "Passwords (2)");
        let p = Past { item: "settings".into(), keys: vec!["gap".into(), "dock".into()], ..Past::default() };
        assert_eq!(past_title(&p), "Gap, Show the dock");
    }
}
