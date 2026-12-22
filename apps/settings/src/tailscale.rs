//! Settings › Tailscale: LiteAura's Tailscale setup assistant (Settings ›
//! Remote › Public URL), drawn natively.
//!
//! Every decision is the shared `tsassist` crate's, through `lite-tailscale`
//! (system Tailscale or a private copy, which step comes next, which link to
//! open). The page draws one card per step with its actions, a QR code and
//! Open/Copy for the links a person must open, and the Funnel switch when an
//! app gave its port (`lite-settings tailscale 4242:8443`); without one it
//! lists what the node publishes.
//!
//! The assistant runs on a worker thread made the first time the page shows;
//! answers come through a channel and a byte on a socket the window polls.
//! The page asks for the status only while it is on screen: every second
//! while something moves (a download, a sign-in, a wait for the tailnet
//! admin), every three seconds otherwise, never while Settings is closed.

use std::io::Read;
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use lite_core::theme::{accent, c, dim, fg};
use lite_tailscale::tsassist::qr_matrix;
use lite_tailscale::{Action, Controller, Mode, Problem, ProblemCode, Status, Step, Target, Task};
use lite_ui::button::{Button, ButtonKind};
use lite_ui::canvas::fill_rrect;
use lite_ui::clipboard::Clipboard;
use lite_ui::dialog::{Confirm, DialogEvent, Prompt};
use lite_ui::feedback::{progress, Toast};
use lite_ui::field::ToggleRow;
use lite_ui::icons::IconFn;
use lite_ui::tiny_skia::{Color, Pixmap};
use lite_ui::{i18n, icon, icons, inside, qr, theme, Canvas, Key, Text, Weight, R};

/// A point of the page that does something.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum TsHit {
    Install,
    Start,
    Stop,
    UseSystem,
    Grant,
    CopyCommand,
    UsePrivate,
    SignIn,
    Cancel,
    Rename,
    Disconnect,
    SignOut,
    Open(Link),
    Copy(Link),
    Funnel,
}

/// The links the page shows.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Link {
    /// Sign in to Tailscale.
    Login,
    /// Allow Funnel in the tailnet (its admin).
    Enable,
    /// The app's public URL.
    Url,
}

impl Link {
    fn index(self) -> usize {
        self as usize
    }
}

/// What a click asks of the panel.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Effect {
    None,
    /// Repaint the panel.
    Repaint,
    /// A browser was asked to open a link: get out of its way.
    Close,
}

enum Req {
    Poll,
    Act(Action),
    Target(Option<Target>),
}

enum Reply {
    Status(Box<Status>),
    Refused(Problem),
}

/// The thread that owns the assistant.
struct Worker {
    tx: Sender<Req>,
    rx: Receiver<Reply>,
    wake: UnixStream,
    /// Requests sent and not answered yet.
    pending: usize,
}

impl Worker {
    fn spawn(target: Option<Target>) -> Option<Worker> {
        let (wake_r, wake_w) = UnixStream::pair().ok()?;
        wake_r.set_nonblocking(true).ok()?;
        let (tx, req_rx) = channel::<Req>();
        let (reply_tx, rx) = channel::<Reply>();
        std::thread::Builder::new()
            .name("tailscale".into())
            .spawn(move || {
                let mut ctl = Controller::new(target);
                let send = |r: Reply| {
                    let _ = reply_tx.send(r);
                    let _ = (&wake_w).write_all_byte();
                };
                while let Ok(req) = req_rx.recv() {
                    match req {
                        Req::Poll => send(Reply::Status(Box::new(ctl.status()))),
                        Req::Act(a) => {
                            if let Err(p) = ctl.act(a) {
                                send(Reply::Refused(p));
                            }
                            send(Reply::Status(Box::new(ctl.refresh())));
                        }
                        Req::Target(t) => {
                            if ctl.target() != t.as_ref() {
                                ctl = Controller::new(t);
                            }
                            send(Reply::Status(Box::new(ctl.refresh())));
                        }
                    }
                }
            })
            .ok()?;
        Some(Worker { tx, rx, wake: wake_r, pending: 0 })
    }

    fn send(&mut self, r: Req) {
        if self.tx.send(r).is_ok() {
            self.pending += 1;
        }
    }
}

/// One byte on the wake socket.
trait WakeByte {
    fn write_all_byte(self) -> std::io::Result<()>;
}

impl WakeByte for &UnixStream {
    fn write_all_byte(self) -> std::io::Result<()> {
        use std::io::Write;
        let mut s = self;
        s.write(&[1]).map(|_| ())
    }
}

/// A dialog over the panel.
pub enum Dialog {
    Rename(Prompt),
    /// Disconnect or sign out of the machine's own Tailscale.
    Confirm(Confirm, Action),
}

/// How often the page asks while something moves, and otherwise.
const FAST: Duration = Duration::from_secs(1);
const SLOW: Duration = Duration::from_secs(3);

const PAD: f32 = 14.0;
const GAP: f32 = 10.0;
const TITLE: f32 = 14.0;
const SUB: f32 = 12.5;
const SUB_LINE: f32 = 17.0;
const BTN_H: f32 = 30.0;
const BTN_TEXT: f32 = 12.5;
const QR_MAX: u32 = 124;

#[derive(Default)]
pub struct Page {
    worker: Option<Worker>,
    pub status: Option<Status>,
    target: Option<Target>,
    /// An action was sent and has not been answered.
    acting: bool,
    next_poll: Option<Instant>,
    /// The QR pictures of the login link, the approval link and the URL.
    qrs: [Option<(String, Pixmap)>; 3],
    funnel_row: ToggleRow,
    lines: Vec<(usize, usize)>,
    rects: Vec<R>,
    pub dialog: Option<Dialog>,
    clip: Option<Clipboard>,
    pub toast: Toast,
    /// The Funnel was on at the last status (a toast when it comes on).
    was_on: Option<bool>,
    /// Why the last action was refused, shown until the next one.
    refused: Option<Problem>,
}

fn tr(key: &str) -> &'static str {
    i18n::tn("settings.remote.ts", key)
}

fn tr_remote(key: &str) -> &'static str {
    i18n::tn("settings.remote", key)
}

macro_rules! glyph {
    ($f:ident, $name:literal) => {
        fn $f(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
            icon::draw(cv, $name, cx, cy, s, color);
        }
    };
}
glyph!(globe, "ui/globe");
glyph!(key, "ui/key");
glyph!(unlink, "ui/unlink");

/// A button of a card.
struct Btn {
    hit: TsHit,
    label: &'static str,
    icon: IconFn,
    kind: ButtonKind,
}

fn btn(hit: TsHit, label: &'static str, icon: IconFn) -> Btn {
    Btn { hit, label, icon, kind: ButtonKind::Ghost }
}


impl Page {
    /// The page comes on screen (with the app's port when `target` is
    /// `Some(..)`, keeping the last one when `None`): ask now.
    pub fn show(&mut self, target: Option<Option<Target>>) {
        if self.worker.is_none() {
            if let Some(t) = &target {
                self.target = t.clone();
            }
            self.worker = Worker::spawn(self.target.clone());
            self.poll_now();
            return;
        }
        match target {
            Some(t) if t != self.target => {
                self.target = t.clone();
                self.status = None;
                self.send(Req::Target(t));
            }
            _ => self.poll_now(),
        }
    }

    fn send(&mut self, r: Req) {
        if let Some(w) = &mut self.worker {
            w.send(r);
        }
    }

    fn poll_now(&mut self) {
        if self.worker.as_ref().is_some_and(|w| w.pending == 0) {
            self.send(Req::Poll);
        }
        self.next_poll = None;
    }

    /// Something moves: ask every second.
    fn moving(&self) -> bool {
        self.acting || self.status.as_ref().is_none_or(|s| s.task.is_some() || s.login_url.is_some() || s.enable_url.is_some())
    }

    /// When the next status is due (only asked while the page shows).
    pub fn deadline(&self) -> Option<Instant> {
        self.next_poll
    }

    /// Called on every tick while the page shows: asks when it is time.
    pub fn tick(&mut self, now: Instant) {
        if self.next_poll.is_some_and(|t| now >= t) {
            self.poll_now();
        }
    }

    /// The page went off screen: nothing more is asked.
    pub fn hidden(&mut self) {
        self.next_poll = None;
    }

    pub fn fds(&self) -> Vec<BorrowedFd<'_>> {
        let mut v = Vec::new();
        if let Some(w) = &self.worker {
            v.push(w.wake.as_fd());
        }
        if let Some(c) = &self.clip {
            v.push(c.fd());
        }
        v
    }

    /// A descriptor of [`Page::fds`] is readable; true when the page changed.
    /// `visible`: the page is on screen (the next ask is planned).
    pub fn fd_ready(&mut self, index: usize, visible: bool) -> bool {
        if index == 1 || self.worker.is_none() {
            if let Some(c) = self.clip.as_mut() {
                c.dispatch();
            }
            return false;
        }
        let Some(w) = self.worker.as_mut() else { return false };
        let mut buf = [0u8; 64];
        while matches!((&w.wake).read(&mut buf), Ok(n) if n > 0) {}
        let mut changed = false;
        let mut got_status = false;
        while let Ok(r) = w.rx.try_recv() {
            match r {
                Reply::Status(mut s) => {
                    w.pending = w.pending.saturating_sub(1);
                    got_status = true;
                    if s.problem.is_none() {
                        s.problem = self.refused.clone();
                    }
                    if self.status.as_deref_eq(&s) {
                        continue;
                    }
                    if self.was_on == Some(false) && s.funnel_on {
                        self.toast.show(tr_remote("funnelOn").into(), false);
                    }
                    self.was_on = Some(s.funnel_on);
                    self.status = Some(*s);
                    changed = true;
                }
                // Shown in the problem card with the status that follows.
                Reply::Refused(p) => self.refused = Some(p),
            }
        }
        if got_status && w.pending == 0 {
            if self.acting {
                self.acting = false;
                changed = true;
            }
            if visible {
                self.next_poll = Some(Instant::now() + if self.moving() { FAST } else { SLOW });
            }
        }
        if changed {
            self.refresh_qrs();
        }
        changed
    }

    /// The QR pictures follow the links.
    fn refresh_qrs(&mut self) {
        let Some(s) = &self.status else { return };
        let urls = [
            if s.signed_in { None } else { s.login_url.clone() },
            if s.funnel_on { None } else { s.enable_url.clone() },
            s.url.clone().filter(|_| s.funnel_on),
        ];
        for (slot, url) in self.qrs.iter_mut().zip(urls) {
            match url {
                None => *slot = None,
                Some(u) if slot.as_ref().is_some_and(|(have, _)| *have == u) => {}
                Some(u) => {
                    *slot = qr_matrix(&u).and_then(|m| qr::pixmap(m.width, &m.dark, QR_MAX)).map(|pm| (u, pm));
                }
            }
        }
    }

    fn url(&self, l: Link) -> Option<String> {
        let s = self.status.as_ref()?;
        match l {
            Link::Login => s.login_url.clone(),
            Link::Enable => s.enable_url.clone(),
            Link::Url => s.url.clone(),
        }
    }

    // ---------- actions ----------

    fn act(&mut self, a: Action) {
        if self.acting || self.worker.is_none() {
            return;
        }
        self.acting = true;
        self.refused = None;
        self.send(Req::Act(a));
    }

    fn busy(&self) -> bool {
        self.acting || self.status.as_ref().is_some_and(|s| s.task.is_some())
    }

    /// A press on `hit`.
    pub fn click(&mut self, hit: TsHit, text: &Text, win: (f32, f32)) -> Effect {
        let Some(s) = self.status.clone() else { return Effect::None };
        let task = s.task.is_some();
        // Only Cancel and the links work while something runs.
        let free = matches!(hit, TsHit::Cancel | TsHit::Open(_) | TsHit::Copy(_) | TsHit::CopyCommand)
            || (hit == TsHit::Funnel && s.task == Some(Task::EnablingFunnel));
        if !free && (self.acting || task) {
            return Effect::None;
        }
        match hit {
            TsHit::Install => self.act(Action::Install),
            TsHit::Start => self.act(Action::Start),
            TsHit::Stop => self.act(Action::Stop),
            TsHit::UseSystem => self.act(Action::UseSystem),
            TsHit::Grant => self.act(Action::GrantOperator),
            TsHit::UsePrivate => self.act(Action::UsePrivate),
            TsHit::SignIn => self.act(Action::SignIn),
            TsHit::Cancel => {
                // Cancel goes straight to the assistant, even while an action is answered.
                self.send(Req::Act(Action::Cancel));
            }
            TsHit::Funnel if s.task == Some(Task::EnablingFunnel) => self.send(Req::Act(Action::Cancel)),
            TsHit::Funnel => {
                let on = !s.funnel_on;
                self.act(if on { Action::FunnelOn } else { Action::FunnelOff });
                if !on {
                    self.toast.show(tr_remote("funnelOff").into(), false);
                }
            }
            TsHit::Rename => {
                let mut p = Prompt::new(tr("renamePrompt").into(), s.machine.as_deref().unwrap_or(""), i18n::t("common.ok"), i18n::t("common.cancel"));
                p.layout(text, win.0, win.1);
                self.dialog = Some(Dialog::Rename(p));
            }
            TsHit::Disconnect | TsHit::SignOut => {
                let a = if hit == TsHit::Disconnect { Action::Disconnect } else { Action::SignOut };
                if s.mode == Mode::System {
                    // The machine's Tailscale: every program on it goes offline.
                    let label = if hit == TsHit::Disconnect { tr("disconnect") } else { tr("signOut") };
                    let mut c = Confirm::new(tr("confirmSystem").into(), label, i18n::t("common.cancel"), hit == TsHit::SignOut);
                    c.layout(text, win.0, win.1);
                    self.dialog = Some(Dialog::Confirm(c, a));
                } else {
                    self.act(a);
                }
            }
            TsHit::CopyCommand => {
                if let Some(cmd) = s.operator_command.clone() {
                    self.copy(cmd, false);
                }
            }
            TsHit::Copy(l) => {
                if let Some(u) = self.url(l) {
                    self.copy(u, l == Link::Url);
                }
            }
            TsHit::Open(l) => {
                if let Some(u) = self.url(l) {
                    if open_url(&u) {
                        return Effect::Close;
                    }
                    self.toast.show(i18n::t("lite.settings.ts.openFailed").into(), true);
                }
            }
        }
        Effect::Repaint
    }

    fn copy(&mut self, text: String, url: bool) {
        if self.clip.is_none() {
            self.clip = Clipboard::connect();
        }
        let ok = match self.clip.as_mut() {
            Some(c) => {
                c.set(text);
                true
            }
            None => false,
        };
        let key = match (url, ok) {
            (true, true) => "urlCopied",
            (true, false) => "urlCopyFailed",
            (false, true) => "linkCopied",
            (false, false) => "copyFailed",
        };
        self.toast.show(tr_remote(key).into(), !ok);
    }

    /// A key while a dialog is open; true when it took the key.
    pub fn key(&mut self, k: Key) -> bool {
        let ev = match &mut self.dialog {
            Some(Dialog::Rename(p)) => p.key(k),
            Some(Dialog::Confirm(..)) if k.code == lite_ui::keys::code::ESC => DialogEvent::Cancel,
            Some(Dialog::Confirm(..)) if k.code == lite_ui::keys::code::ENTER => DialogEvent::Submit,
            Some(Dialog::Confirm(..)) => DialogEvent::None,
            None => return false,
        };
        self.dialog_event(ev);
        true
    }

    /// A press while a dialog is open.
    pub fn dialog_press(&mut self, text: &Text, x: f32, y: f32) {
        let ev = match &mut self.dialog {
            Some(Dialog::Rename(p)) => p.press(text, x, y),
            Some(Dialog::Confirm(c, _)) if inside(c.ok_r, x, y) => DialogEvent::Submit,
            Some(Dialog::Confirm(c, _)) if inside(c.cancel_r, x, y) || !inside(c.card, x, y) => DialogEvent::Cancel,
            _ => DialogEvent::None,
        };
        self.dialog_event(ev);
    }

    fn dialog_event(&mut self, ev: DialogEvent) {
        match ev {
            DialogEvent::Cancel => self.dialog = None,
            DialogEvent::Submit => match self.dialog.take() {
                Some(Dialog::Rename(p)) => {
                    let name = p.value().trim().to_string();
                    let same = self.status.as_ref().and_then(|s| s.machine.as_deref()) == Some(name.as_str());
                    if !name.is_empty() && !same {
                        self.act(Action::Rename { name });
                    }
                }
                Some(Dialog::Confirm(_, a)) => self.act(a),
                None => {}
            },
            _ => {}
        }
    }

    /// Paints the open dialog over a `w`×`h` surface.
    pub fn paint_dialog(&self, cv: &mut Canvas, text: &mut Text, w: f32, h: f32, hover: [f32; 2]) {
        match &self.dialog {
            Some(Dialog::Rename(p)) => p.paint(cv, text, (0.0, 0.0, w, h), hover),
            Some(Dialog::Confirm(c, _)) => c.paint(cv, text, (0.0, 0.0, w, h), hover),
            None => {}
        }
    }

    /// The dialog's cancel and OK buttons.
    pub fn dialog_buttons(&self) -> Option<[R; 2]> {
        match &self.dialog {
            Some(Dialog::Rename(p)) => Some([p.cancel_r, p.ok_r]),
            Some(Dialog::Confirm(c, _)) => Some([c.cancel_r, c.ok_r]),
            None => None,
        }
    }

    // ---------- painting ----------

    /// A short line for the row that opens the page (the last status known).
    pub fn summary(&self) -> Option<String> {
        let s = self.status.as_ref()?;
        Some(if s.signed_in {
            [s.machine.as_deref().or(s.dns_name.as_deref()), s.tailnet.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" · ")
        } else if !s.installed {
            tr("program").to_string()
        } else if !s.daemon_running {
            tr("stopped").to_string()
        } else {
            tr("signedOut").to_string()
        })
    }

    /// Paints the page from `y` in a column `w` wide at `x`; returns where it
    /// ends. Hit zones go to `hits`.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(&mut self, cv: &mut Canvas, text: &mut Text, x: f32, w: f32, mut y: f32, hover: &dyn Fn(TsHit) -> f32, hits: &mut Vec<(R, TsHit)>) -> f32 {
        let Some(s) = self.status.clone() else {
            text.draw(cv, tr_remote("reading"), x, y + 18.0, 13.0, Weight::Regular, dim());
            return y + 30.0;
        };
        let task = s.task.clone();
        let busy = self.busy();
        let user = s.mode == Mode::User;
        let system = s.mode == Mode::System;

        // Tailscale itself.
        let sub = match &task {
            Some(Task::Installing { done, total }) => {
                let pct = total.map(|t| (100 * done / t.max(1)).min(100)).unwrap_or(0);
                i18n::tf("settings.remote.ts.downloading", &[("percent", &pct.to_string())])
            }
            _ if !s.installed => tr("notInstalled").to_string(),
            _ if system => i18n::tf("settings.remote.ts.systemCopy", &[("version", s.version.as_deref().unwrap_or(""))]),
            _ => i18n::tf("settings.remote.ts.privateCopy", &[("version", s.version.as_deref().unwrap_or(""))]),
        };
        let installing = matches!(task, Some(Task::Installing { .. }));
        let mut buttons = Vec::new();
        if s.step == Step::Install && !installing {
            buttons.push(Btn { kind: ButtonKind::Secondary, ..btn(TsHit::Install, tr("install"), icons::download) });
        }
        let extra = if installing { 14.0 } else { 0.0 };
        let (ey, end) = self.card(cv, text, (x, y, w), "ui/download", s.installed, tr("program"), &sub, None, &buttons, extra, busy, hover, hits);
        if let Some(Task::Installing { done, total }) = &task {
            let frac = total.map(|t| *done as f32 / t.max(1) as f32).unwrap_or(0.0);
            progress(cv, (x + 46.0, ey + 4.0, w - 46.0 - PAD, 6.0), frac, false);
        }
        y = end + GAP;

        // The private daemon (user mode; the machine's own is the machine's).
        if user && s.installed {
            let starting = task == Some(Task::Starting);
            let sub = if starting {
                tr("starting")
            } else if s.daemon_running {
                tr("running")
            } else {
                tr("stopped")
            };
            let mut b = Vec::new();
            if !s.daemon_running && !starting {
                b.push(Btn { kind: ButtonKind::Secondary, ..btn(TsHit::Start, tr("start"), icons::play) });
            }
            if s.daemon_running {
                b.push(btn(TsHit::Stop, tr("stop"), icons::stop));
            }
            if s.system_running {
                b.push(btn(TsHit::UseSystem, tr("useSystem"), icons::monitor));
            }
            let (_, end) = self.card(cv, text, (x, y, w), "ui/power", s.daemon_running, tr("service"), sub, None, &b, 0.0, busy, hover, hits);
            y = end + GAP;
        }

        // The operator permission on the machine's daemon.
        if system && s.step == Step::Permission {
            let sub = i18n::tf("settings.remote.ts.permissionHint", &[("command", s.operator_command.as_deref().unwrap_or(""))]);
            let mut b = Vec::new();
            if s.helper.is_some() {
                b.push(Btn { kind: ButtonKind::Secondary, ..btn(TsHit::Grant, tr("grant"), key) });
            }
            b.push(btn(TsHit::CopyCommand, tr("copyCommand"), icons::copy));
            b.push(btn(TsHit::UsePrivate, tr("usePrivate"), icons::user));
            if task == Some(Task::Granting) {
                b.push(btn(TsHit::Cancel, i18n::t("common.cancel"), icons::close));
            }
            let (_, end) = self.card(cv, text, (x, y, w), "ui/lock", false, tr("permission"), &sub, None, &b, 0.0, busy, hover, hits);
            y = end + GAP;
        }

        // The account.
        let reachable = s.installed && s.daemon_running && s.can_write;
        if reachable || s.signed_in {
            let stopped = s.backend_state.as_deref() == Some("Stopped");
            let sub = if s.signed_in {
                [s.machine.as_deref().or(s.dns_name.as_deref()), s.tailnet.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" · ")
            } else if task == Some(Task::SigningIn) && s.login_url.is_none() {
                tr("signingIn").into()
            } else if stopped {
                tr("disconnected").into()
            } else {
                tr("signedOut").into()
            };
            let mut b = Vec::new();
            let signing = task == Some(Task::SigningIn);
            if !s.signed_in && !signing {
                b.push(Btn { kind: ButtonKind::Secondary, ..btn(TsHit::SignIn, if stopped { tr("connect") } else { tr("signIn") }, icons::user) });
            }
            if signing {
                b.push(btn(TsHit::Cancel, i18n::t("common.cancel"), icons::close));
            }
            if s.signed_in && task.is_none() {
                b.push(btn(TsHit::Rename, tr("rename"), icons::pencil));
                b.push(btn(TsHit::Disconnect, tr("disconnect"), icons::power));
            }
            if (s.signed_in || stopped) && task.is_none() {
                b.push(Btn { kind: ButtonKind::Danger, ..btn(TsHit::SignOut, tr("signOut"), unlink) });
            }
            let login = if s.signed_in { None } else { s.login_url.clone() };
            let extra = login.as_ref().map_or(0.0, |_| self.link_height(text, w - 46.0 - PAD, tr("loginHint")));
            let (ey, end) = self.card(cv, text, (x, y, w), "ui/user", s.signed_in, tr("account"), &sub, None, &b, extra, busy, hover, hits);
            if let Some(url) = login {
                self.link_block(cv, text, (x + 46.0, ey, w - 46.0 - PAD), Link::Login, tr("loginHint"), &url, hover, hits);
            }
            y = end + GAP;
        }

        // Funnel for the app that gave its port, or what the node publishes.
        if s.signed_in && self.target.is_some() {
            y = self.funnel_card(cv, text, x, w, y, &s, hover, hits) + GAP;
        } else if s.signed_in && !s.routes.is_empty() {
            y = self.routes_card(cv, text, x, w, y, &s) + GAP;
        }

        // What went wrong last.
        if let Some(p) = &s.problem {
            let mut line = i18n::t(&format!("settings.remote.ts.problem.{}", problem_key(p.code))).to_string();
            if !p.detail.is_empty() && p.code != ProblemCode::AccessDenied {
                line += &i18n::tf("settings.remote.errorNote", &[("error", &p.detail)]);
            }
            let danger = theme::current().color("palette.danger");
            let (_, end) = self.card(cv, text, (x, y, w), "ui/warning", false, "", &line, Some(danger), &[], 0.0, busy, hover, hits);
            y = end + GAP;
        }
        y
    }

    /// The Funnel card: the switch, its state, the approval link, the URL.
    #[allow(clippy::too_many_arguments)]
    fn funnel_card(&mut self, cv: &mut Canvas, text: &mut Text, x: f32, w: f32, y: f32, s: &Status, hover: &dyn Fn(TsHit) -> f32, hits: &mut Vec<(R, TsHit)>) -> f32 {
        let inner = w - 2.0 * PAD;
        if self.funnel_row.label.is_empty() {
            self.funnel_row = ToggleRow::new(tr_remote("publicUrl"), tr_remote("publicUrlHint"));
        }
        let row_h = self.funnel_row.layout(&*text, inner);
        let enabling = s.task == Some(Task::EnablingFunnel);
        let line = if enabling {
            tr("enabling").to_string()
        } else if s.funnel_on {
            let this = tr_remote("thisDevice");
            i18n::tf("settings.remote.tailscaleOn", &[("host", s.dns_name.as_deref().unwrap_or(this))])
        } else {
            i18n::t("lite.settings.ts.funnelOff").to_string()
        };
        let enable = if s.funnel_on { None } else { s.enable_url.clone() };
        let url = s.url.clone().filter(|_| s.funnel_on);
        let link_w = inner;
        let mut h = PAD + row_h + 4.0;
        if enable.is_none() {
            h += lite_ui::theme::line(SUB_LINE) + 6.0;
        }
        if enable.is_some() {
            h += self.link_height(text, link_w, tr("enableHint")) + 6.0;
        }
        if url.is_some() {
            h += self.qr_side(Link::Url) as f32 + 8.0;
        }
        if enabling {
            h += BTN_H + 6.0;
        }
        h += PAD - 4.0;
        fill_rrect(cv, x, y, w, h, 12.0, c("panel.tile"));
        let rr = (x + PAD, y + PAD - 4.0, inner, row_h);
        let on = if s.funnel_on { 1.0 } else { 0.0 };
        self.funnel_row.paint(cv, text, rr, on, hover(TsHit::Funnel));
        hits.push((rr, TsHit::Funnel));
        let mut cy = y + PAD + row_h + 4.0;
        if enable.is_none() {
            text.draw_fit(cv, &line, x + PAD, cy + 12.0, SUB, Weight::Regular, dim(), inner);
            cy += lite_ui::theme::line(SUB_LINE) + 6.0;
        }
        if let Some(u) = &enable {
            let lh = self.link_height(text, link_w, tr("enableHint"));
            self.link_block(cv, text, (x + PAD, cy, link_w), Link::Enable, tr("enableHint"), u, hover, hits);
            cy += lh + 6.0;
        }
        if let Some(u) = &url {
            let side = self.qr_side(Link::Url) as f32;
            if let Some((_, pm)) = &self.qrs[Link::Url.index()] {
                qr::paint(cv, pm.as_ref(), x + PAD, cy);
            }
            let tx = x + PAD + side + 14.0;
            let tw = (x + w - PAD - tx).max(40.0);
            text.draw_fit(cv, u, tx, cy + 18.0, 13.0, Weight::Mono, fg(), tw);
            let b = [btn(TsHit::Copy(Link::Url), tr_remote("copyUrl"), icons::copy)];
            self.buttons(cv, text, tx, cy + 30.0, tw, &b, false, hover, hits);
            cy += side + 8.0;
        }
        if enabling {
            let b = [btn(TsHit::Cancel, i18n::t("common.cancel"), icons::close)];
            self.buttons(cv, text, x + PAD, cy, inner, &b, false, hover, hits);
        }
        y + h
    }

    /// The node's serve and Funnel routes (no app gave a port).
    fn routes_card(&mut self, cv: &mut Canvas, text: &mut Text, x: f32, w: f32, y: f32, s: &Status) -> f32 {
        let inner = w - 2.0 * PAD;
        let dns = s.dns_name.clone().unwrap_or_default();
        let n = s.routes.len().min(6);
        let h = PAD + 20.0 + n as f32 * 36.0 + PAD - 6.0;
        fill_rrect(cv, x, y, w, h, 12.0, c("panel.tile"));
        text.draw_fit(cv, tr_remote("publicUrlHeading"), x + PAD, y + PAD + 12.0, TITLE, Weight::Medium, c("panel.label"), inner);
        let mut cy = y + PAD + 20.0;
        for r in s.routes.iter().take(n) {
            let url = lite_tailscale::route_url(&dns, r);
            let mark = if r.funnel { accent() } else { dim() };
            lite_ui::canvas::fill_circle(cv, x + PAD + 4.0, cy + 13.0, 4.0, mark);
            text.draw_fit(cv, &url, x + PAD + 16.0, cy + 17.0, 13.0, Weight::Mono, fg(), inner - 16.0);
            text.draw_fit(cv, &format!("→ {}", r.proxy), x + PAD + 16.0, cy + 32.0, 11.5, Weight::Regular, dim(), inner - 16.0);
            cy += 36.0;
        }
        y + h
    }

    fn qr_side(&self, l: Link) -> u32 {
        self.qrs[l.index()].as_ref().map_or(0, |(_, pm)| pm.width())
    }

    /// Height of a link block `w` wide.
    fn link_height(&mut self, text: &Text, w: f32, hint: &str) -> f32 {
        let side = QR_MAX as f32;
        let tw = (w - side - 14.0).max(80.0);
        text.wrap(hint, SUB, Weight::Regular, tw, &mut self.lines);
        let lines = self.lines.len() as f32;
        let b = link_buttons(Link::Login);
        let right = lines * lite_ui::theme::line(SUB_LINE) + 26.0 + self.buttons_height(text, tw, &b);
        right.max(side) + 4.0
    }

    /// A link a person must open: QR, hint, the URL, Open and Copy.
    #[allow(clippy::too_many_arguments)]
    fn link_block(&mut self, cv: &mut Canvas, text: &mut Text, r: (f32, f32, f32), l: Link, hint: &str, url: &str, hover: &dyn Fn(TsHit) -> f32, hits: &mut Vec<(R, TsHit)>) {
        let (x, y, w) = r;
        let side = QR_MAX as f32;
        if let Some((_, pm)) = &self.qrs[l.index()] {
            qr::paint(cv, pm.as_ref(), x, y + 2.0);
        }
        let tx = x + side + 14.0;
        let tw = (w - side - 14.0).max(80.0);
        text.wrap(hint, SUB, Weight::Regular, tw, &mut self.lines);
        let mut cy = y + 2.0;
        let lines = std::mem::take(&mut self.lines);
        for &(a, b) in &lines {
            cy += lite_ui::theme::line(SUB_LINE);
            if let Some(line) = hint.get(a..b) {
                text.draw(cv, line, tx, cy - 4.0, SUB, Weight::Regular, dim());
            }
        }
        self.lines = lines;
        text.draw_fit(cv, url, tx, cy + 16.0, 12.5, Weight::Mono, fg(), tw);
        let b = link_buttons(l);
        self.buttons(cv, text, tx, cy + 26.0, tw, &b, false, hover, hits);
    }

    /// A row of small buttons from (x, y), wrapping in `w`; returns where it ends.
    #[allow(clippy::too_many_arguments)]
    fn buttons(&mut self, cv: &mut Canvas, text: &mut Text, x: f32, y: f32, w: f32, b: &[Btn], disabled: bool, hover: &dyn Fn(TsHit) -> f32, hits: &mut Vec<(R, TsHit)>) -> f32 {
        let widths: Vec<f32> = b.iter().map(|b| Button::new(b.label, b.kind).icon(b.icon).size(BTN_TEXT).width(&*text)).collect();
        let mut rects = std::mem::take(&mut self.rects);
        let end = lite_ui::data::flow(widths, x, y, w, BTN_H, 6.0, &mut rects);
        for (r, b) in rects.iter().zip(b) {
            let off = disabled && !matches!(b.hit, TsHit::Cancel | TsHit::Copy(_) | TsHit::Open(_) | TsHit::CopyCommand);
            Button::new(b.label, b.kind).icon(b.icon).size(BTN_TEXT).disabled(off).paint(cv, text, *r, if off { 0.0 } else { hover(b.hit) });
            if !off {
                hits.push((*r, b.hit));
            }
        }
        self.rects = rects;
        end
    }

    /// Height of the buttons of a card in `w`.
    fn buttons_height(&mut self, text: &Text, w: f32, b: &[Btn]) -> f32 {
        if b.is_empty() {
            return 0.0;
        }
        let widths: Vec<f32> = b.iter().map(|b| Button::new(b.label, b.kind).icon(b.icon).size(BTN_TEXT).width(text)).collect();
        let mut rects = std::mem::take(&mut self.rects);
        let end = lite_ui::data::flow(widths, 0.0, 0.0, w, BTN_H, 6.0, &mut rects);
        self.rects = rects;
        end + 8.0
    }

    /// A step's card: its icon (a check when done), title, status line and
    /// buttons, with `extra` px for more under them. Returns where the extra
    /// part starts and where the card ends.
    #[allow(clippy::too_many_arguments)]
    fn card(&mut self, cv: &mut Canvas, text: &mut Text, r: (f32, f32, f32), lead: &str, done: bool, title: &str, sub: &str, sub_color: Option<Color>, b: &[Btn], extra: f32, busy: bool, hover: &dyn Fn(TsHit) -> f32, hits: &mut Vec<(R, TsHit)>) -> (f32, f32) {
        let (x, y, w) = r;
        let tx = x + 46.0;
        let tw = w - 46.0 - PAD;
        text.wrap(sub, SUB, Weight::Regular, tw, &mut self.lines);
        let title_h = if title.is_empty() { 0.0 } else { 20.0 };
        let sub_h = self.lines.len() as f32 * lite_ui::theme::line(SUB_LINE);
        let bh = self.buttons_height(text, tw, b);
        let head = PAD + title_h + sub_h + if bh > 0.0 { 8.0 + bh - 8.0 } else { 0.0 };
        let h = head + extra + PAD;
        if cv.visible(x, y, w, h) {
            fill_rrect(cv, x, y, w, h, 12.0, c("panel.tile"));
            let (name, color) = if done { ("ui/check", accent()) } else { (lead, sub_color.unwrap_or_else(fg)) };
            icon::draw(cv, name, x + 24.0, y + PAD + 9.0, 20.0, color);
            let mut cy = y + PAD;
            if !title.is_empty() {
                text.draw_fit(cv, title, tx, cy + 14.0, TITLE, Weight::Medium, c("panel.label"), tw);
                cy += title_h;
            }
            let lines = std::mem::take(&mut self.lines);
            for &(a, bb) in &lines {
                if let Some(line) = sub.get(a..bb) {
                    text.draw(cv, line, tx, cy + 12.0, SUB, Weight::Regular, sub_color.unwrap_or_else(dim));
                }
                cy += lite_ui::theme::line(SUB_LINE);
            }
            self.lines = lines;
        }
        if !b.is_empty() {
            self.buttons(cv, text, tx, y + PAD + title_h + sub_h + 8.0, tw, b, busy, hover, hits);
        }
        (y + head, y + h)
    }
}

/// Open and Copy for a link.
fn link_buttons(l: Link) -> [Btn; 2] {
    [Btn { kind: ButtonKind::Secondary, ..btn(TsHit::Open(l), tr("open"), globe) }, btn(TsHit::Copy(l), tr("copyLink"), icons::copy)]
}

/// The i18n name of a problem code (`tsassist::ProblemCode`'s serde name).
fn problem_key(code: ProblemCode) -> &'static str {
    match code {
        ProblemCode::UnsupportedArch => "unsupported_arch",
        ProblemCode::Download => "download",
        ProblemCode::Checksum => "checksum",
        ProblemCode::Unpack => "io",
        ProblemCode::DaemonExited => "daemon_exited",
        ProblemCode::AccessDenied => "access_denied",
        ProblemCode::NoHelper => "no_helper",
        ProblemCode::HelperFailed => "helper_failed",
        ProblemCode::Command => "command",
        ProblemCode::Timeout => "timeout",
        ProblemCode::Busy => "busy",
        ProblemCode::InvalidName => "invalid_name",
        ProblemCode::NotReady => "not_ready",
        ProblemCode::Io => "io",
    }
}

/// Opens `url` in the browser through xdg-open, detached. False when there
/// is no xdg-open.
pub(crate) fn open_url(url: &str) -> bool {
    use std::os::unix::process::CommandExt;
    let mut cmd = std::process::Command::new("xdg-open");
    cmd.arg(url).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    // SAFETY: setsid is async-signal-safe; nothing else runs in the child.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    match cmd.spawn() {
        Ok(mut child) => {
            let _ = std::thread::Builder::new().name("xdg-open".into()).stack_size(64 * 1024).spawn(move || {
                let _ = child.wait();
            });
            true
        }
        Err(_) => false,
    }
}

/// Status equality through an Option (fewer repaints).
trait SameStatus {
    fn as_deref_eq(&self, other: &Status) -> bool;
}

impl SameStatus for Option<Status> {
    fn as_deref_eq(&self, other: &Status) -> bool {
        self.as_ref() == Some(other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_problem_has_a_message_key() {
        let en: serde_json::Value = serde_json::from_str(include_str!("../i18n/en.json")).unwrap();
        for code in [
            ProblemCode::UnsupportedArch,
            ProblemCode::Download,
            ProblemCode::Checksum,
            ProblemCode::Unpack,
            ProblemCode::DaemonExited,
            ProblemCode::AccessDenied,
            ProblemCode::NoHelper,
            ProblemCode::HelperFailed,
            ProblemCode::Command,
            ProblemCode::Timeout,
            ProblemCode::Busy,
            ProblemCode::InvalidName,
            ProblemCode::NotReady,
            ProblemCode::Io,
        ] {
            let key = format!("settings.remote.ts.problem.{}", problem_key(code));
            assert!(en.get(&key).is_some(), "{key}");
        }
    }
}
