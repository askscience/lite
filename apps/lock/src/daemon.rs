//! `lite-lock --daemon`: locks when nobody is there and before sleep, and turns the
//! screens off. One thread that sleeps in `poll`:
//!
//! - **Idle** comes from the compositor (`ext-idle-notify-v1`): one event when the
//!   time is up, one when the user is back. A film holds it off with
//!   `idle-inhibit` (the compositor's own rule) or, for programs that ask over
//!   D-Bus (browsers), `org.freedesktop.ScreenSaver`, which this answers.
//! - **Sleep** comes from logind (systemd's or elogind): a delay inhibitor makes it
//!   wait until the session is locked. Without logind the power menu's Suspend
//!   locks first (`lite_core::system::suspend`).
//! - `loginctl lock-session` locks. `unlock-session` does nothing: any program of
//!   the user may ask for it, and only the password opens this lock.
//!
//! The times are Settings › Display's ([`lite_core::Settings`]); `reload` reads them
//! again. The process that holds the shell's start line ([`run`]) is only a parent
//! that starts the real one (`--idle`, [`watch`]) again should it die (or lose the
//! system bus), after turning the screens back on.

use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixDatagram;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use lite_core::{sway, Settings};
use lite_sys::dbus::{Bus, Value};
use lite_ui::wayland_client::globals::{registry_queue_init, GlobalList, GlobalListContents};
use lite_ui::wayland_client::protocol::{wl_registry::WlRegistry, wl_seat::WlSeat};
use lite_ui::wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use lite_ui::wayland_protocols::ext::idle_notify::v1::client::{
    ext_idle_notification_v1::{self, ExtIdleNotificationV1},
    ext_idle_notifier_v1::ExtIdleNotifierV1,
};

use crate::APP;

/// While locked the screens go off after this long, whatever the longer setting.
const LOCKED_OFF: Duration = Duration::from_secs(60);

pub fn run() -> i32 {
    let mut pause = Duration::from_secs(1);
    loop {
        let mut cmd = Command::new(crate::exe());
        cmd.arg("--idle").stdin(Stdio::null());
        // SAFETY: prctl is async-signal-safe; the child ends with this process.
        unsafe {
            cmd.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
        match cmd.status() {
            Ok(s) if s.success() => return 0,
            Ok(s) => eprintln!("{APP}: the idle watch ended ({s}); starting it again"),
            Err(e) => {
                eprintln!("{APP}: {e}");
                return 1;
            }
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_secs(60));
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Timer {
    Lock,
    Off,
}

#[derive(Default)]
struct State {
    fired: Vec<(Timer, bool)>,
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &WlRegistry, _: <WlRegistry as Proxy>::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<WlSeat, ()> for State {
    fn event(_: &mut Self, _: &WlSeat, _: <WlSeat as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<ExtIdleNotifierV1, ()> for State {
    fn event(_: &mut Self, _: &ExtIdleNotifierV1, _: <ExtIdleNotifierV1 as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<ExtIdleNotificationV1, Timer> for State {
    fn event(st: &mut Self, _: &ExtIdleNotificationV1, ev: ext_idle_notification_v1::Event, t: &Timer, _: &Connection, _: &QueueHandle<Self>) {
        match ev {
            ext_idle_notification_v1::Event::Idled => st.fired.push((*t, true)),
            ext_idle_notification_v1::Event::Resumed => st.fired.push((*t, false)),
            _ => {}
        }
    }
}

/// The times of the two timers in milliseconds; `None`: the timer is off. A program
/// that holds the screen awake stops both, unless the session is locked: what it
/// shows is not seen then.
fn times(s: &Settings, locked: bool, held: bool) -> (Option<u32>, Option<u32>) {
    let ms = |min: u32| (min > 0).then(|| min.min(24 * 60) * 60_000);
    let off = ms(s.screen_off_after);
    if locked {
        return (None, off.map(|o| o.min(LOCKED_OFF.as_millis() as u32)));
    }
    if held {
        return (None, None);
    }
    (ms(s.lock_after), off)
}

/// The programs that asked for the screen to stay on (`ScreenSaver.Inhibit`).
#[derive(Default)]
struct Holds {
    next: u32,
    list: Vec<(u32, String)>,
}

impl Holds {
    fn add(&mut self, who: &str) -> u32 {
        self.next = self.next.wrapping_add(1).max(1);
        self.list.push((self.next, who.to_string()));
        self.next
    }

    /// Only the program that asked may let go.
    fn drop_one(&mut self, cookie: u32, who: &str) {
        self.list.retain(|(c, w)| *c != cookie || w != who);
    }

    fn gone(&mut self, who: &str) {
        self.list.retain(|(_, w)| w != who);
    }
}

/// Answers `org.freedesktop.ScreenSaver` on the session bus. `None` without a bus,
/// or when another program already does.
fn screensaver(holds: Arc<Mutex<Holds>>) -> Option<Bus> {
    let mut b = Bus::session().ok()?;
    b.timeout = Duration::from_secs(5);
    if !b.request_name("org.freedesktop.ScreenSaver").ok()? {
        return None;
    }
    b.add_match("type='signal',sender='org.freedesktop.DBus',member='NameOwnerChanged',arg2=''").ok()?;
    b.set_handler(Box::new(move |m| {
        if m.interface != "org.freedesktop.ScreenSaver" && !m.interface.is_empty() {
            return None;
        }
        let mut h = holds.lock().ok()?;
        match m.member.as_str() {
            "Inhibit" => Some(Ok(vec![Value::U32(h.add(&m.sender))])),
            "UnInhibit" => {
                h.drop_one(m.body.first().and_then(Value::as_i64)? as u32, &m.sender);
                Some(Ok(vec![]))
            }
            "Lock" => {
                lock_soon();
                Some(Ok(vec![]))
            }
            "GetActive" => Some(Ok(vec![Value::Bool(crate::is_locked())])),
            "SimulateUserActivity" => Some(Ok(vec![])),
            _ => None,
        }
    }));
    Some(b)
}

const LOGIN: &str = "org.freedesktop.login1";
const LOGIN_PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";

/// logind, with the inhibitor that makes a sleep wait for the lock.
struct Login {
    bus: Bus,
    session: String,
    delay: Option<OwnedFd>,
}

impl Login {
    fn connect() -> Option<Login> {
        let mut b = Bus::system_with_fds().ok()?;
        b.timeout = Duration::from_secs(5);
        if !b.has_owner(LOGIN) {
            return None;
        }
        b.add_match(&format!("type='signal',sender='{LOGIN}',interface='{MANAGER}',member='PrepareForSleep'")).ok()?;
        // This session's object, for `loginctl lock-session`.
        let id = std::env::var("XDG_SESSION_ID").unwrap_or_else(|_| "auto".into());
        let path = b.call(LOGIN, LOGIN_PATH, MANAGER, "GetSession", vec![Value::str(id)]).ok().and_then(|r| r.first().and_then(Value::as_str).map(str::to_string)).unwrap_or_default();
        // `auto` answers with an alias; the signals come from the real path.
        let session = b.get_prop(LOGIN, &path, "org.freedesktop.login1.Session", "Id").ok().and_then(|v| v.as_str().map(str::to_string)).and_then(|id| b.call(LOGIN, LOGIN_PATH, MANAGER, "GetSession", vec![Value::str(id)]).ok()).and_then(|r| r.first().and_then(Value::as_str).map(str::to_string)).unwrap_or(path);
        if !session.is_empty() {
            let _ = b.add_match(&format!("type='signal',sender='{LOGIN}',interface='org.freedesktop.login1.Session',member='Lock',path='{session}'"));
        }
        Some(Login { bus: b, session, delay: None })
    }

    /// Takes or lets go of the inhibitor.
    fn hold(&mut self, on: bool) {
        if !on {
            self.delay = None;
        } else if self.delay.is_none() {
            let args = ["sleep", APP, "Locks the screen before sleep", "delay"].map(Value::str).to_vec();
            match self.bus.call_fd(LOGIN, LOGIN_PATH, MANAGER, "Inhibit", args) {
                Ok(fd) => self.delay = Some(fd),
                Err(e) => eprintln!("{APP}: logind's inhibitor: {e}"),
            }
        }
    }
}

/// Locks without holding the loop.
fn lock_soon() {
    std::thread::spawn(crate::lock_now);
}

fn power(on: bool) {
    sway::run_once(if on { "output * power on" } else { "output * power off" });
}

struct Watch {
    globals: GlobalList,
    qh: QueueHandle<State>,
    seat: Option<WlSeat>,
    notifier: Option<ExtIdleNotifierV1>,
    timers: Vec<ExtIdleNotificationV1>,
    set: (Option<u32>, Option<u32>),
}

impl Watch {
    /// Makes the timers for `times` when they changed.
    fn arm(&mut self, times: (Option<u32>, Option<u32>)) {
        if times == self.set {
            return;
        }
        self.set = times;
        for t in self.timers.drain(..) {
            t.destroy();
        }
        if self.notifier.is_none() && times != (None, None) {
            self.seat = self.globals.bind(&self.qh, 1..=1, ()).ok();
            self.notifier = self.globals.bind(&self.qh, 1..=1, ()).ok();
            if self.notifier.is_none() {
                eprintln!("{APP}: the compositor has no ext-idle-notify-v1: no lock when idle");
            }
        }
        let (Some(n), Some(seat)) = (&self.notifier, &self.seat) else { return };
        for (ms, t) in [(times.0, Timer::Lock), (times.1, Timer::Off)] {
            if let Some(ms) = ms {
                self.timers.push(n.get_idle_notification(ms, seat, &self.qh, t));
            }
        }
    }
}

/// The daemon proper: until the compositor goes away.
pub fn watch() -> i32 {
    let Ok(conn) = Connection::connect_to_env() else {
        eprintln!("{APP}: no Wayland compositor");
        return 0;
    };
    let Ok((globals, mut queue)): Result<(GlobalList, EventQueue<State>), _> = registry_queue_init(&conn) else { return 0 };
    let mut w = Watch { qh: queue.handle(), globals, seat: None, notifier: None, timers: Vec::new(), set: (None, None) };
    let mut st = State::default();

    let path = lite_ui::app::socket_path(APP);
    let _ = std::fs::create_dir_all(crate::dir());
    let _ = std::fs::remove_file(&path);
    let Ok(sock) = UnixDatagram::bind(&path) else { return 1 };
    let _ = sock.set_nonblocking(true);

    // The last watch may have died with the screens off, or the lock's keeper with
    // the session locked: put both right.
    power(true);
    if crate::abandoned() {
        lock_soon();
    }

    let holds: Arc<Mutex<Holds>> = Arc::default();
    let mut saver = screensaver(holds.clone());
    let mut login = Login::connect();
    let mut set = Settings::load();
    let mut locked = crate::is_locked();
    let mut off = false;
    loop {
        if let Some(l) = login.as_mut() {
            l.hold(set.lock_on_suspend);
        }
        let held = holds.lock().is_ok_and(|h| !h.list.is_empty());
        w.arm(times(&set, locked, held));
        if conn.flush().is_err() {
            return 0;
        }
        let Some(guard) = queue.prepare_read() else {
            if queue.dispatch_pending(&mut st).is_err() {
                return 0;
            }
            continue;
        };
        let fds: [RawFd; 4] = [
            guard.connection_fd().as_raw_fd(),
            sock.as_raw_fd(),
            login.as_ref().map_or(-1, |l| l.bus.fd().as_raw_fd()),
            saver.as_ref().map_or(-1, |b| b.fd().as_raw_fd()),
        ];
        let mut p = fds.map(|fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 });
        // Signals that came in while a call waited for its reply are here already.
        let waiting = [login.as_ref().is_some_and(|l| l.bus.has_signals()), saver.as_ref().is_some_and(Bus::has_signals)];
        let timeout = if waiting.contains(&true) { 0 } else { -1 };
        // SAFETY: four valid entries; negative descriptors are skipped.
        if unsafe { libc::poll(p.as_mut_ptr(), p.len() as libc::nfds_t, timeout) } < 0 {
            drop(guard);
            continue;
        }
        if p[0].revents != 0 {
            if guard.read().is_err() {
                return 0;
            }
        } else {
            drop(guard);
        }
        if queue.dispatch_pending(&mut st).is_err() {
            return 0;
        }
        for (timer, idle) in std::mem::take(&mut st.fired) {
            match (timer, idle) {
                (Timer::Lock, true) => lock_soon(),
                (Timer::Off, true) => {
                    off = true;
                    power(false);
                }
                (Timer::Off, false) if off => {
                    off = false;
                    power(true);
                }
                _ => {}
            }
        }
        if p[1].revents != 0 {
            let mut buf = [0u8; 256];
            while let Ok(n) = sock.recv(&mut buf) {
                match std::str::from_utf8(&buf[..n]).unwrap_or("").trim() {
                    "lock" => lock_soon(),
                    // A Touch Bar that started asks what it may show.
                    "touchbar" => {
                        lite_core::bus::send(lite_core::bus::TOUCHBAR, if locked { "locked" } else { "unlocked" });
                    }
                    "reload" => set = Settings::load(),
                    "locked" => locked = true,
                    "unlocked" => {
                        locked = false;
                        // New timers start from now: the screens must be on.
                        if std::mem::take(&mut off) {
                            power(true);
                        }
                    }
                    _ => {}
                }
            }
        }
        if p[2].revents != 0 || waiting[0] {
            if let Some(l) = login.as_mut() {
                match l.bus.signals() {
                    Ok(list) => {
                        for m in list {
                            match (m.member.as_str(), m.body.first().and_then(Value::as_bool)) {
                                ("PrepareForSleep", Some(true)) if set.lock_on_suspend => {
                                    // Locked, or not: the machine sleeps after this.
                                    if !crate::lock_now() {
                                        eprintln!("{APP}: could not lock before sleep");
                                    }
                                    l.delay = None;
                                    // Until it is awake again no new inhibitor.
                                    wait_awake(&mut l.bus);
                                    off = false;
                                    power(true);
                                }
                                ("Lock", _) if m.path == l.session => lock_soon(),
                                _ => {}
                            }
                        }
                    }
                    // The system bus went away: start over, with a new one if there is.
                    Err(_) => return 1,
                }
            }
        }
        if p[3].revents != 0 || waiting[1] {
            if let Some(b) = saver.as_mut() {
                match b.signals() {
                    Ok(list) => {
                        if let Ok(mut h) = holds.lock() {
                            for m in list.iter().filter(|m| m.member == "NameOwnerChanged") {
                                h.gone(m.body.first().and_then(Value::as_str).unwrap_or("-"));
                            }
                        }
                    }
                    Err(_) => saver = None,
                }
            }
        }
    }
}

/// Waits for logind's word that the machine is awake (or gives up: the sleep was
/// called off and nobody said so).
fn wait_awake(b: &mut Bus) {
    let until = std::time::Instant::now() + Duration::from_secs(20);
    while std::time::Instant::now() < until {
        match b.wait_signals(Duration::from_secs(2)) {
            Ok(l) if l.iter().any(|m| m.member == "PrepareForSleep" && m.body.first().and_then(Value::as_bool) == Some(false)) => return,
            Ok(_) => {}
            Err(_) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timers_follow_the_settings_and_the_lock() {
        let s = Settings { lock_after: 5, screen_off_after: 10, ..Settings::default() };
        assert_eq!(times(&s, false, false), (Some(300_000), Some(600_000)));
        // Locked: no second lock, and the screens go off sooner.
        assert_eq!(times(&s, true, false), (None, Some(60_000)));
        assert_eq!(times(&s, true, true), (None, Some(60_000)));
        assert_eq!(times(&s, false, true), (None, None));
        let never = Settings { lock_after: 0, screen_off_after: 0, ..s };
        assert_eq!(times(&never, false, false), (None, None));
        assert_eq!(times(&never, true, false), (None, None));
    }

    #[test]
    fn only_who_asked_lets_the_screen_go() {
        let mut h = Holds::default();
        let (a, b) = (h.add(":1.5"), h.add(":1.6"));
        h.drop_one(a, ":1.6");
        assert_eq!(h.list.len(), 2);
        h.drop_one(a, ":1.5");
        h.gone(":1.6");
        assert!(h.list.is_empty() && a != b);
    }
}
