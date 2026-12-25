//! lite-installer: puts Lite on a disk, from the live USB stick. A port of
//! LiteAura's installer: language and keyboard, disk, account, (on a T2 Mac
//! the system version), review, progress.
//!
//! The logic is `lite-installer-core`'s; this is the window. What writes to the
//! disk is `lite-installer-helper`, as root; the window only asks it.
//!
//! `lite-installer simulate [pc|blank|mac|none]` shows a made-up computer and
//! installs nothing (also a message to the running window).

mod diskmap;
mod view;
mod worker;

use std::os::fd::BorrowedFd;
use std::time::{Duration, Instant};

use lite_installer_core::layout::Sizes;
use lite_installer_core::plan::{JobStatus, Mode, Role, PROFILE_GENERIC, PROFILE_T2};
use lite_installer_core::rpc::{Helper, Request, Response};
use lite_installer_core::sim;
use lite_installer_core::wizard::{Field, Step, Wizard};
use lite_ui::anim::Fades;
use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec, BTN_LEFT};
use lite_ui::autocomplete::{AcKey, Autocomplete, Suggestion};
use crate::diskmap::{DiskMap, MapHit};
use lite_ui::feedback::Empty;
use lite_ui::field::{FieldEvent, TextField};
use lite_ui::geom::inflate;
use lite_ui::parts::PageTitle;
use lite_ui::scroll::Scroll;
use lite_ui::top::{self, Top};
use lite_ui::{i18n, inside, keys, Canvas, Key, Text, R};

use worker::Worker;

pub const APP: &str = "lite-installer";

/// How often the progress of an install is asked for.
const POLL: Duration = Duration::from_millis(600);
/// What a key moves a boundary by.
const NUDGE: i64 = 1 << 30;

/// The fields, in the order Tab goes through them.
pub const LOCALE: usize = 0;
pub const KEYBOARD: usize = 1;
pub const TIMEZONE: usize = 2;
pub const FULL_NAME: usize = 3;
pub const USERNAME: usize = 4;
pub const HOSTNAME: usize = 5;
pub const PASSWORD: usize = 6;
pub const PASSWORD2: usize = 7;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    Step(u8),
    Back,
    Next,
    Refresh,
    More,
    Field(u8),
    Disk(u8),
    Intent(Mode),
    /// The bar of the disk as it is, or as it will be.
    Map(bool),
    /// A partition chosen to install in.
    Root(u8),
    /// A free space chosen to install in.
    Gap(u8),
    Confirm,
    Swap,
    Home,
    Profile(bool),
    Ack,
    Install,
    Cancel,
    Retry,
    Restart,
    ToReview,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Screen {
    Loading,
    /// Not the live session: there is nothing to install from.
    NotLive,
    /// The helper did not answer.
    Down,
    Steps(Step),
    Progress,
}

#[derive(Clone, Copy)]
struct Drag {
    role: Role,
    x: f32,
    sizes: Sizes,
    per_px: f64,
}

pub struct Installer {
    pub id: Id,
    pub w: f32,
    pub h: f32,
    pub text: Text,
    worker: Option<Worker>,
    /// What each answer on its way is for.
    asked: std::collections::VecDeque<Asked>,
    pub simulated: bool,
    pub screen: Screen,
    pub wizard: Wizard,
    pub job: JobStatus,
    polled: Instant,
    cancelling: bool,
    pub fields: [TextField; 8],
    pub focus: Option<usize>,
    pub list: Autocomplete,
    matches: Vec<String>,
    /// Next was pressed on a step that is not done: say what is missing.
    pub show_errors: bool,
    pub top: Top<Hit>,
    pub title: PageTitle,
    pub empty: Empty,
    pub scroll: Scroll,
    pub hits: Vec<(R, Hit)>,
    pub fx: Fades<Hit>,
    fx_running: bool,
    pub now_map: DiskMap,
    pub after_map: DiskMap,
    /// The role each part of the "after" bar ends, where it can be moved.
    pub after_roles: Vec<Option<Role>>,
    /// The boundary the arrow keys move.
    pub handle: Option<Role>,
    drag: Option<Drag>,
    pub lines: Vec<(usize, usize)>,
    pointer: (f32, f32),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Asked {
    Options,
    Probe,
    Check,
    Apply,
    Status,
    Cancel,
}

impl Installer {
    fn new(id: Id) -> Installer {
        let fields = std::array::from_fn(|i| if i >= PASSWORD { TextField::password(128) } else { TextField::new("") });
        Installer {
            id,
            w: 960.0,
            h: 640.0,
            text: Text::new(),
            worker: None,
            asked: Default::default(),
            simulated: false,
            screen: Screen::NotLive,
            wizard: Wizard::new(),
            job: JobStatus::default(),
            polled: Instant::now(),
            cancelling: false,
            fields,
            focus: None,
            list: Autocomplete::new(""),
            matches: Vec::new(),
            show_errors: false,
            top: Top::default(),
            title: PageTitle::default(),
            empty: Empty::default(),
            scroll: Scroll::default(),
            hits: Vec::new(),
            fx: Fades::default(),
            fx_running: false,
            now_map: DiskMap::default(),
            after_map: DiskMap::default(),
            after_roles: Vec::new(),
            handle: None,
            drag: None,
            lines: Vec::new(),
            pointer: (0.0, 0.0),
        }
    }

    fn installing(&self) -> bool {
        self.screen == Screen::Progress && !self.job.done
    }

    /// Starts over with a backend: the helper, or a made-up machine.
    fn start(&mut self, machine: Option<&str>) {
        if self.installing() {
            return;
        }
        let backend: Box<dyn lite_installer_core::rpc::Backend + Send> = match machine {
            Some(name) => match sim::Sim::new(name) {
                Some(sim) => Box::new(sim),
                None => return,
            },
            None => Box::new(Helper::default()),
        };
        self.simulated = machine.is_some();
        self.wizard = Wizard::new();
        self.asked.clear();
        self.job = JobStatus::default();
        self.cancelling = false;
        self.focus = None;
        self.list.close();
        for f in &mut self.fields {
            f.wipe();
            f.focused = false;
        }
        self.scroll.reset();
        match Worker::start(backend) {
            Ok(worker) => {
                self.worker = Some(worker);
                self.screen = Screen::Loading;
                self.ask(Asked::Options, Request::Options);
                self.ask(Asked::Probe, Request::Probe);
            }
            Err(e) => {
                eprintln!("{APP}: cannot start the worker thread: {e}");
                self.screen = Screen::Down;
            }
        }
    }

    fn ask(&mut self, what: Asked, request: Request) {
        if let Some(worker) = &self.worker {
            self.asked.push_back(what);
            worker.send(request);
        }
    }

    fn answer(&mut self, response: Response) {
        let Some(what) = self.asked.pop_front() else { return };
        match (what, response) {
            (Asked::Options, Response::Options(o)) => {
                let var = |name: &str| std::env::var(name).unwrap_or_default();
                self.wizard.set_options(o, &var("LANG"), &var("XKB_DEFAULT_LAYOUT"));
                for (i, v) in [(LOCALE, &self.wizard.locale), (KEYBOARD, &self.wizard.keyboard), (TIMEZONE, &self.wizard.timezone)] {
                    self.fields[i].set(v);
                }
                self.fields[HOSTNAME].set(&self.wizard.hostname);
            }
            (Asked::Probe, Response::Probe(p)) => {
                self.wizard.set_probe(p);
                if self.screen == Screen::Loading {
                    self.screen = Screen::Steps(Step::Region);
                }
            }
            (Asked::Check, Response::Validation(v)) => self.wizard.checked = Some(v),
            (Asked::Check, Response::Error(e)) => self.wizard.checked = Some(lite_installer_core::plan::ValidationResult { ok: false, errors: vec![e] }),
            (Asked::Apply, Response::Started { .. }) => {}
            (Asked::Status, Response::Status(status)) => self.job = status,
            (Asked::Apply, Response::Error(e)) => self.fail(e),
            // The helper is gone: its install, if any, finishes without the window.
            (Asked::Status, Response::Error(e)) => self.fail(e),
            (Asked::Options | Asked::Probe, Response::Error(e)) => {
                eprintln!("{APP}: {e}");
                self.screen = Screen::Down;
                self.worker = None;
                self.asked.clear();
            }
            _ => {}
        }
    }

    fn fail(&mut self, error: String) {
        self.job.done = true;
        self.job.success = false;
        self.job.stage = "failed".into();
        self.job.error = Some(error);
    }

    pub fn step(&self) -> Option<Step> {
        match self.screen {
            Screen::Steps(s) => Some(s),
            _ => None,
        }
    }

    /// Whether every step before the `i`th is done.
    fn reachable(&self, i: usize) -> bool {
        self.wizard.steps().iter().take(i).all(|s| self.wizard.step_done(*s))
    }

    fn go(&mut self, step: Step) {
        self.blur();
        self.screen = Screen::Steps(step);
        self.show_errors = false;
        self.handle = None;
        self.scroll.reset();
        self.fx.reset();
        if step == Step::Review {
            self.wizard.touch();
            if let Some(plan) = self.wizard.plan() {
                self.ask(Asked::Check, Request::Validate { plan });
            }
        }
    }

    fn shift(&mut self, by: isize) {
        let steps = self.wizard.steps();
        let Some(at) = self.step().and_then(|s| steps.iter().position(|x| *x == s)) else { return };
        if by > 0 && !self.wizard.step_done(steps[at]) {
            self.show_errors = true;
            return;
        }
        if let Some(&s) = at.checked_add_signed(by).and_then(|i| steps.get(i)) {
            self.go(s);
        }
    }

    fn options(&self, field: usize) -> &[String] {
        match field {
            LOCALE => &self.wizard.options.locales,
            KEYBOARD => &self.wizard.options.keyboards,
            _ => &self.wizard.options.timezones,
        }
    }

    fn region_value(&self, field: usize) -> &str {
        match field {
            LOCALE => &self.wizard.locale,
            KEYBOARD => &self.wizard.keyboard,
            _ => &self.wizard.timezone,
        }
    }

    /// The matches of what is typed in a list field.
    fn filter(&mut self, field: usize) {
        let typed = self.fields[field].text().to_lowercase().replace(' ', "_");
        self.matches = self.options(field).iter().filter(|o| o.to_lowercase().contains(&typed)).cloned().collect();
        self.list.set(self.matches.iter().map(|m| Suggestion { avatar: String::new(), ..Suggestion::new(m, "") }).collect());
        if typed.is_empty() {
            self.list.active = self.matches.iter().position(|m| m == self.region_value(field)).unwrap_or(0);
        }
    }

    fn focus_field(&mut self, field: usize) {
        if self.focus == Some(field) {
            return;
        }
        self.blur();
        self.focus = Some(field);
        self.fields[field].focused = true;
        if field <= TIMEZONE {
            self.fields[field].set("");
            self.filter(field);
        }
    }

    fn blur(&mut self) {
        if let Some(i) = self.focus.take() {
            self.fields[i].focused = false;
            if i <= TIMEZONE {
                let value = self.region_value(i).to_string();
                self.fields[i].set(&value);
            }
        }
        self.list.close();
    }

    fn pick(&mut self, i: usize) {
        let (Some(field), Some(value)) = (self.focus, self.matches.get(i).cloned()) else { return };
        match field {
            LOCALE => self.wizard.locale = value,
            KEYBOARD => self.wizard.keyboard = value,
            TIMEZONE => self.wizard.timezone = value,
            _ => return,
        }
        self.wizard.touch();
        self.blur();
    }

    fn typed(&mut self, field: usize) {
        if field <= TIMEZONE {
            self.filter(field);
            return;
        }
        let which = [Field::FullName, Field::Username, Field::Hostname, Field::Password, Field::Password2][field - FULL_NAME];
        self.wizard.set(which, self.fields[field].text());
        if field == USERNAME {
            self.fields[HOSTNAME].set(&self.wizard.hostname);
        }
    }

    /// The rows of the disk page, by the number their hits carry.
    pub fn disk_path(&self, i: u8) -> Option<String> {
        self.wizard.shown_disks().get(i as usize).map(|d| d.path.clone())
    }

    fn press(&mut self, cx: &mut Cx<Self>, hit: Hit) {
        if !matches!(hit, Hit::Field(_)) {
            self.blur();
        }
        match hit {
            Hit::Step(i) => {
                if let Some(&s) = self.wizard.steps().get(i as usize) {
                    if self.reachable(i as usize) {
                        self.go(s);
                    }
                }
            }
            Hit::Back => self.shift(-1),
            Hit::Next => self.shift(1),
            Hit::Refresh => self.ask(Asked::Probe, Request::Probe),
            Hit::Field(i) => self.focus_field(i as usize),
            Hit::Disk(i) => {
                if let Some(path) = self.disk_path(i) {
                    self.wizard.choose_disk(&path);
                    self.handle = None;
                }
            }
            Hit::Intent(mode) => {
                if self.wizard.disk_info().is_some_and(|d| self.wizard.offers(d, mode)) && mode != self.wizard.mode {
                    self.wizard.set_mode(mode);
                    self.handle = None;
                }
            }
            Hit::Root(i) => {
                if let Some(path) = self.wizard.disk_info().and_then(|d| d.children.get(i as usize)).map(|p| p.path.clone()) {
                    self.wizard.choose_root(&path);
                }
            }
            Hit::Gap(i) => {
                if let Some(start) = self.wizard.disk_info().and_then(|d| lite_installer_core::layout::gaps(d).get(i as usize).map(|g| g.extent.start_bytes)) {
                    self.wizard.choose_gap(start);
                }
            }
            Hit::Confirm => {
                let on = !self.wizard.root_confirmed;
                self.wizard.set_root_confirmed(on);
            }
            Hit::Swap | Hit::Home => {
                let (s, usable) = (self.wizard.sizes, self.wizard.usable());
                let sizes = if hit == Hit::Swap { s.with_swap(s.swap == 0, usable) } else { s.with_home(s.home == 0, usable) };
                self.wizard.set_sizes(sizes);
                self.handle = None;
            }
            Hit::Profile(t2) => {
                self.wizard.profile = if t2 { PROFILE_T2 } else { PROFILE_GENERIC }.into();
                self.wizard.touch();
            }
            Hit::Ack => {
                if self.wizard.checked.as_ref().is_some_and(|c| c.ok) {
                    self.wizard.ack = !self.wizard.ack;
                }
            }
            Hit::Install => {
                if self.wizard.step_done(Step::Review) {
                    if let Some(plan) = self.wizard.plan() {
                        let confirm_serial = plan.target.serial.clone();
                        self.screen = Screen::Progress;
                        self.job = JobStatus { stage: "queued".into(), ..Default::default() };
                        self.cancelling = false;
                        self.scroll.reset();
                        self.ask(Asked::Apply, Request::Apply { plan, confirm_serial });
                        // The password is in the plan on its way; keep none here.
                        self.fields[PASSWORD].wipe();
                        self.fields[PASSWORD2].wipe();
                        self.wizard.password.clear();
                        self.wizard.password2.clear();
                        self.polled = Instant::now();
                    }
                }
            }
            Hit::Cancel => {
                if self.installing() && !self.cancelling {
                    self.cancelling = true;
                    self.ask(Asked::Cancel, Request::Cancel);
                }
            }
            Hit::ToReview => {
                // The password was let go of: the account is asked again.
                self.go(Step::Account);
            }
            Hit::Retry => self.start(None),
            Hit::Restart => {
                if self.simulated {
                    cx.quit();
                } else {
                    lite_core::system::reboot();
                }
            }
            Hit::More | Hit::Map(_) => {}
        }
        cx.mark(self.id);
    }

    pub fn cancelling(&self) -> bool {
        self.cancelling
    }

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        // The top lies over the page: its hits were added last.
        self.hits.iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, h)| *h)
    }

    fn map_press(&mut self, cx: &mut Cx<Self>, after: bool, x: f32, y: f32) {
        self.blur();
        let map = if after { &self.after_map } else { &self.now_map };
        match map.hit(x, y) {
            Some(MapHit::Handle(i)) if after => {
                if let Some(Some(role)) = self.after_roles.get(i).copied() {
                    self.handle = Some(role);
                    self.drag = Some(Drag { role, x, sizes: self.wizard.sizes, per_px: map.per_px() });
                }
            }
            Some(MapHit::Part(i) | MapHit::Handle(i)) => {
                let spans = if after { self.wizard.after_spans() } else { self.wizard.now_spans() };
                if let Some(span) = spans.get(i).cloned() {
                    if let Some(hit) = view::span_hit(&self.wizard, &span) {
                        self.press(cx, hit);
                    }
                }
            }
            None => {}
        }
        cx.mark(self.id);
    }

    fn resize(&mut self, role: Role, from: Sizes, delta: i64) {
        let sizes = from.resize(self.wizard.usable(), role, delta);
        self.wizard.set_sizes(sizes);
    }
}

impl App for Installer {
    fn targets(&self, _id: Id, out: &mut lite_ui::nav::Targets) {
        out.hits(&self.hits);
    }

    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        self.paint_all(cv);
    }

    fn configured(&mut self, _cx: &mut Cx<Self>, _id: Id, w: u32, h: u32) {
        (self.w, self.h) = (w as f32, h as f32);
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, _id: Id) {
        // Closing would not stop the helper, only hide what it is doing.
        if !self.installing() {
            cx.quit();
        }
    }

    fn keeps_awake(&self) -> Option<Id> {
        self.installing().then_some(self.id)
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        if let Some(machine) = msg.strip_prefix("simulate ") {
            self.start(Some(machine.trim()));
            cx.mark(self.id);
        }
    }

    fn own_key(&self, _id: Id, k: &Key) -> bool {
        let typing = self.focus.is_some() && matches!(k.code, keys::code::TAB | keys::code::ENTER | keys::code::UP | keys::code::DOWN | keys::code::LEFT | keys::code::RIGHT | keys::code::ESC);
        typing || self.handle.is_some() && matches!(k.code, keys::code::LEFT | keys::code::RIGHT)
    }

    fn key_repeat(&self) -> bool {
        self.focus.is_some() || self.handle.is_some()
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                self.pointer = (x, y);
                if let Some(d) = self.drag {
                    let delta = ((x - d.x) as f64 * d.per_px) as i64;
                    self.resize(d.role, d.sizes, delta);
                    cx.mark(id);
                    return;
                }
                if self.list.is_open() && self.list.pointer(x, y) {
                    cx.mark_area(id, self.list.area());
                }
                let h = self.hit_at(x, y);
                self.fx.hover(h);
            }
            Pointer::Leave => {
                self.fx.hover(None);
            }
            Pointer::Release { .. } => {
                if self.drag.take().is_some() {
                    cx.mark(id);
                }
            }
            Pointer::Press { button: BTN_LEFT, x, y } => {
                self.pointer = (x, y);
                if self.list.contains(x, y) {
                    if let Some(i) = self.list.press(x, y) {
                        self.pick(i);
                    }
                    cx.mark(id);
                    return;
                }
                match self.hit_at(x, y) {
                    Some(Hit::Map(after)) => self.map_press(cx, after, x, y),
                    Some(Hit::Field(i)) => {
                        let i = i as usize;
                        let was = self.focus == Some(i);
                        self.press(cx, Hit::Field(i as u8));
                        if was {
                            if let Some((r, _)) = self.hits.iter().find(|(_, h)| *h == Hit::Field(i as u8)) {
                                self.fields[i].click(&self.text, *r, x, view::FIELD_TEXT);
                            }
                        }
                    }
                    Some(h) => {
                        self.handle = None;
                        self.press(cx, h);
                    }
                    None => {
                        if self.focus.is_some() {
                            self.blur();
                            cx.mark(id);
                        }
                        if y < top::H {
                            cx.begin_move(id);
                        }
                    }
                }
            }
            Pointer::Scroll { dy } => {
                if self.list.contains(self.pointer.0, self.pointer.1) {
                    if self.list.scroll(dy) {
                        cx.mark_area(id, self.list.area());
                    }
                } else if self.scroll.by(dy) {
                    cx.mark(id);
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if let Some(i) = self.focus {
            match self.list.key(&k) {
                AcKey::Pick(m) => {
                    self.pick(m);
                    cx.mark(self.id);
                    return;
                }
                AcKey::Moved | AcKey::Closed => {
                    cx.mark(self.id);
                    return;
                }
                AcKey::Ignored => {}
            }
            match k.code {
                keys::code::ESC => self.blur(),
                keys::code::TAB => {
                    let last = if i <= TIMEZONE { TIMEZONE } else { PASSWORD2 };
                    let first = if i <= TIMEZONE { LOCALE } else { FULL_NAME };
                    let next = if k.shift { if i == first { last } else { i - 1 } } else if i == last { first } else { i + 1 };
                    self.focus_field(next);
                }
                _ => match self.fields[i].key(k) {
                    FieldEvent::Changed => self.typed(i),
                    FieldEvent::Submit => {
                        self.blur();
                        if i > TIMEZONE {
                            self.shift(1);
                        }
                    }
                    FieldEvent::Moved | FieldEvent::Ignored => {}
                },
            }
            cx.mark(self.id);
            return;
        }
        if let (Some(role), keys::code::LEFT | keys::code::RIGHT) = (self.handle, k.code) {
            self.resize(role, self.wizard.sizes, if k.code == keys::code::LEFT { -NUDGE } else { NUDGE });
            cx.mark(self.id);
            return;
        }
        let by = match k.code {
            keys::code::PAGE_DOWN => self.h * 0.8,
            keys::code::PAGE_UP => -self.h * 0.8,
            keys::code::DOWN => 48.0,
            keys::code::UP => -48.0,
            keys::code::ESC => {
                if self.step().is_some() {
                    self.shift(-1);
                    cx.mark(self.id);
                }
                return;
            }
            _ => return,
        };
        if self.scroll.by(by) {
            cx.mark(self.id);
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let running = self.fx.running();
        self.fx_running = !running.is_empty();
        for h in running {
            for (r, _) in self.hits.iter().filter(|(_, x)| *x == h) {
                cx.mark_area(self.id, inflate(*r, 6.0));
            }
        }
        if self.scroll.running() {
            cx.mark(self.id);
        }
        if self.installing() && self.polled.elapsed() >= POLL && !self.asked.contains(&Asked::Status) && !self.asked.contains(&Asked::Apply) {
            self.polled = Instant::now();
            self.ask(Asked::Status, Request::Status);
        }
    }

    fn animating(&self, _id: Id) -> bool {
        self.fx_running || self.scroll.running()
    }

    fn wake_in(&self) -> Option<Duration> {
        self.installing().then_some(POLL)
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        self.worker.iter().map(Worker::fd).collect()
    }

    fn fd_ready(&mut self, cx: &mut Cx<Self>, _index: usize) {
        let answers = self.worker.as_mut().map(Worker::take).unwrap_or_default();
        if !answers.is_empty() {
            for a in answers {
                self.answer(a);
            }
            cx.mark(self.id);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let machine = match args.first().map(String::as_str) {
        None => None,
        Some("simulate" | "--simulate") => {
            let name = args.get(1).map_or("pc", String::as_str);
            if !sim::MACHINES.contains(&name) {
                eprintln!("usage: {APP} [simulate {}]", sim::MACHINES.join("|"));
                std::process::exit(2);
            }
            Some(name.to_string())
        }
        Some(_) => {
            eprintln!("usage: {APP} [simulate {}]", sim::MACHINES.join("|"));
            std::process::exit(2);
        }
    };
    let msg = machine.as_ref().map_or_else(|| "show".to_string(), |m| format!("simulate {m}"));
    if app::send(APP, &msg) {
        return;
    }
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    app::run(APP, |cx: &mut Cx<Installer>| {
        let title = i18n::t("plugin.installer.chrome.installer").to_string();
        let id = cx.open_window(WindowSpec { app_id: APP, title, size: (960, 640), min_size: (340, 420) });
        cx.set_window_controls(id, Some(top::CY));
        let mut app = Installer::new(id);
        // Without the live medium there is nothing to install, and nothing is probed.
        if machine.is_some() || std::path::Path::new("/run/live/medium").exists() {
            app.start(machine.as_deref());
        }
        app
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use lite_installer_core::rpc::Backend;
    use lite_ui::tiny_skia::Pixmap;

    fn shown(machine: &str) -> Installer {
        let mut sim = sim::Sim::new(machine).unwrap();
        let mut app = Installer::new(0);
        app.simulated = true;
        app.asked.push_back(Asked::Options);
        app.screen = Screen::Loading;
        app.answer(sim.handle(Request::Options));
        app.asked.push_back(Asked::Probe);
        app.answer(sim.handle(Request::Probe));
        app
    }

    fn paint(app: &mut Installer, w: u32, h: u32) {
        (app.w, app.h) = (w as f32, h as f32);
        let mut pm = Pixmap::new(w, h).unwrap();
        app.paint_all(&mut Canvas::new(pm.as_mut(), 0, 0, w, h));
    }

    /// Every screen of every made-up machine draws, wide and as a phone.
    #[test]
    fn every_screen_draws() {
        for machine in sim::MACHINES {
            for (w, h) in [(1280, 800), (800, 600), (340, 420), (420, 760)] {
                let mut app = shown(machine);
                for step in app.wizard.steps() {
                    app.go(step);
                    paint(&mut app, w, h);
                    for off in [300.0, 900.0] {
                        app.scroll.jump(off);
                        paint(&mut app, w, h);
                    }
                }
                app.screen = Screen::Progress;
                paint(&mut app, w, h);
                app.fail("x".into());
                paint(&mut app, w, h);
                for screen in [Screen::NotLive, Screen::Down, Screen::Loading] {
                    app.screen = screen;
                    paint(&mut app, w, h);
                }
            }
        }
    }
}
