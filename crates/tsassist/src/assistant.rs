//! The assistant: probes the state, computes the current step, runs actions.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::cli::{action_url, find_program, is_executable, Cli};
use crate::daemon::Supervisor;
use crate::layout::{Layout, Settings};
use crate::types::{Action, Mode, Problem, ProblemCode, ServeRoute, Status, Step, Task};
use crate::{install, localapi, privilege};

/// Where system daemons listen (Debian/Fedora/Arch/Alpine packages and
/// systemd or OpenRC units all use the first; `/run` is the same place on
/// most systems but not all).
pub const SYSTEM_SOCKETS: [&str; 2] = [
    "/var/run/tailscale/tailscaled.sock",
    "/run/tailscale/tailscaled.sock",
];

/// How long a probed status is reused. Probes are LocalAPI reads (cheap),
/// this only folds the bursts of several UI views polling at once.
const STATUS_TTL: Duration = Duration::from_millis(900);
/// A sign-in or a Funnel approval waits for a person; give them time.
const WAIT_FOR_PERSON: Duration = Duration::from_secs(15 * 60);
const QUICK: Duration = Duration::from_secs(30);

/// What the app wants from the assistant.
#[derive(Clone, Debug)]
pub struct Config {
    pub layout: Layout,
    /// What the app's Funnel route forwards to (`http://127.0.0.1:8080`).
    pub target: String,
    /// The node's HTTPS port for the app (443, 8443 or 10000).
    pub https_port: u16,
    /// Mount path of the app's route (`/`).
    pub path: String,
    /// In user mode, run a distro's own `tailscale`/`tailscaled` when both
    /// are installed instead of downloading the official ones.
    pub use_system_binaries: bool,
    /// System daemon sockets to look for.
    pub system_sockets: Vec<PathBuf>,
}

impl Config {
    /// The usual setup: the app at `http://127.0.0.1:<port>` on Funnel :443 `/`.
    pub fn new(root: impl Into<PathBuf>, app_port: u16) -> Self {
        Self {
            layout: Layout::new(root),
            target: format!("http://127.0.0.1:{app_port}"),
            https_port: 443,
            path: "/".into(),
            use_system_binaries: true,
            system_sockets: SYSTEM_SOCKETS.iter().map(PathBuf::from).collect(),
        }
    }
}

/// The daemon a program should talk to right now, for code that only needs
/// to run its own `tailscale` commands (LiteAura's Files plugin).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub mode: Mode,
    pub socket: PathBuf,
    pub cli: Cli,
}

impl Endpoint {
    /// The daemon's status (LocalAPI read).
    pub fn node(&self) -> Option<localapi::NodeInfo> {
        localapi::status(&self.socket).ok().map(|v| localapi::parse_status(&v))
    }
}

/// The running daemon the assistant would drive for `layout`, if any. Uses
/// the default system sockets and the same mode rules as [`Assistant`].
pub fn active_endpoint(layout: &Layout) -> Option<Endpoint> {
    let sockets: Vec<PathBuf> = SYSTEM_SOCKETS.iter().map(PathBuf::from).collect();
    let found = Found::scan(layout, &sockets, true);
    let (socket, cli) = match found.mode {
        Mode::System => (found.system_socket?, found.system_cli.or(found.private_cli)?),
        Mode::User => {
            let socket = layout.socket();
            if !localapi::alive(&socket) {
                return None;
            }
            (socket, found.user_cli?)
        }
    };
    Some(Endpoint {
        mode: found.mode,
        socket: socket.clone(),
        cli: Cli { program: cli, socket: Some(socket) },
    })
}

/// What is on the machine, and the mode that follows from it.
struct Found {
    mode: Mode,
    settings: Settings,
    system_cli: Option<PathBuf>,
    system_socket: Option<PathBuf>,
    /// The system daemon's status, read while looking for it.
    system_status: Option<serde_json::Value>,
    /// The downloaded CLI.
    private_cli: Option<PathBuf>,
    /// The programs user mode would run (downloaded, or the distro's).
    user_cli: Option<PathBuf>,
    user_daemon: Option<PathBuf>,
    from_download: bool,
}

impl Found {
    fn scan(layout: &Layout, sockets: &[PathBuf], use_system_binaries: bool) -> Self {
        let settings = layout.load_settings();
        let system_cli = find_program("tailscale");
        let mut system_socket = None;
        let mut system_status = None;
        for s in sockets {
            if let Ok(v) = localapi::status(s) {
                system_socket = Some(s.clone());
                system_status = Some(v);
                break;
            }
        }
        let private_cli = Some(layout.cli_bin()).filter(|p| is_executable(p));
        let private_daemon = Some(layout.daemon_bin()).filter(|p| is_executable(p));
        let (user_cli, user_daemon, from_download) = match (&private_cli, &private_daemon) {
            (Some(c), Some(d)) => (Some(c.clone()), Some(d.clone()), true),
            _ if use_system_binaries => match (system_cli.clone(), find_program("tailscaled")) {
                (Some(c), Some(d)) => (Some(c), Some(d), false),
                _ => (None, None, false),
            },
            _ => (None, None, false),
        };
        let mode = match settings.mode {
            Some(Mode::User) => Mode::User,
            _ if system_socket.is_some() => Mode::System,
            _ => Mode::User,
        };
        Self {
            mode,
            settings,
            system_cli,
            system_socket,
            system_status,
            private_cli,
            user_cli,
            user_daemon,
            from_download,
        }
    }
}

#[derive(Default)]
struct Live {
    task: Option<Task>,
    problem: Option<Problem>,
    login_url: Option<String>,
    enable_url: Option<String>,
    /// Funnel was asked for and the tailnet must allow it first: turn it on
    /// by itself once the capabilities arrive.
    want_funnel: bool,
    /// The system daemon refused a change.
    access_denied: bool,
    cancel: Arc<AtomicBool>,
    helper: Option<Option<privilege::Helper>>,
    cache: Option<(Instant, Status)>,
}

struct Inner {
    cfg: Config,
    supervisor: Supervisor,
    live: Mutex<Live>,
}

/// The setup assistant. Cheap to clone and shareable across threads; every
/// method blocks briefly at most (long actions run on their own thread).
///
/// A UI polls [`Assistant::status`] while it is visible (every 1 to 3 s)
/// and calls [`Assistant::act`] on a click. Nothing runs between polls: no
/// timer, no background probing.
#[derive(Clone)]
pub struct Assistant {
    inner: Arc<Inner>,
}

impl Assistant {
    pub fn new(cfg: Config) -> Self {
        Self {
            inner: Arc::new(Inner {
                cfg,
                supervisor: Supervisor::default(),
                live: Mutex::new(Live::default()),
            }),
        }
    }

    pub fn config(&self) -> &Config {
        &self.inner.cfg
    }

    fn live(&self) -> MutexGuard<'_, Live> {
        self.inner.live.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Start the private daemon if the user set it to run. Call once when the
    /// app starts.
    pub fn resume(&self) {
        let layout = &self.inner.cfg.layout;
        let settings = layout.load_settings();
        if settings.mode != Some(Mode::User) || !settings.run {
            return;
        }
        let found = self.scan();
        if let Some(daemon) = found.user_daemon {
            if let Err(e) = self.inner.supervisor.start(layout, &daemon) {
                self.live().problem = Some(Problem::new(ProblemCode::DaemonExited, e.to_string()));
            }
        }
    }

    /// Stop the private daemon this assistant supervises (app exit).
    pub fn shutdown(&self) {
        if self.inner.supervisor.active() {
            self.inner.supervisor.stop(&self.inner.cfg.layout);
        }
    }

    /// The current state; reused for under a second.
    pub fn status(&self) -> Status {
        if let Some((at, s)) = &self.live().cache {
            if at.elapsed() < STATUS_TTL {
                return s.clone();
            }
        }
        self.refresh()
    }

    /// Probe now.
    pub fn refresh(&self) -> Status {
        let status = self.probe();
        self.live().cache = Some((Instant::now(), status.clone()));
        self.auto_retry(&status);
        status
    }

    /// The `tailscale` CLI bound to the daemon in use, if both exist.
    pub fn cli(&self) -> Option<Cli> {
        let found = self.scan();
        self.cli_for(&found)
    }

    fn scan(&self) -> Found {
        let cfg = &self.inner.cfg;
        Found::scan(&cfg.layout, &cfg.system_sockets, cfg.use_system_binaries)
    }

    fn cli_for(&self, found: &Found) -> Option<Cli> {
        match found.mode {
            Mode::System => Some(Cli {
                program: found.system_cli.clone().or(found.private_cli.clone())?,
                socket: found.system_socket.clone(),
            }),
            Mode::User => Some(Cli {
                program: found.user_cli.clone()?,
                socket: Some(self.inner.cfg.layout.socket()),
            }),
        }
    }

    fn probe(&self) -> Status {
        let cfg = &self.inner.cfg;
        let found = self.scan();
        let mode = found.mode;
        let (installed, socket, raw) = match mode {
            Mode::System => (
                found.system_cli.is_some() || found.private_cli.is_some(),
                found.system_socket.clone(),
                found.system_status.clone(),
            ),
            Mode::User => {
                let socket = cfg.layout.socket();
                let raw = found.user_cli.as_ref().and_then(|_| localapi::status(&socket).ok());
                (found.user_cli.is_some() && found.user_daemon.is_some(), Some(socket), raw)
            }
        };
        let daemon_running = raw.is_some();
        let info = raw.as_ref().map(localapi::parse_status).unwrap_or_default();
        let routes: Vec<ServeRoute> = match (&socket, daemon_running) {
            (Some(s), true) => localapi::serve_config(s)
                .map(|v| localapi::parse_serve_config(&v))
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        let user = privilege::current_user();
        let mut can_write = true;
        if mode == Mode::System && !privilege::is_root() {
            if let Some(s) = &socket {
                if let Ok(prefs) = localapi::prefs(s) {
                    let operator = localapi::parse_operator(&prefs);
                    can_write = operator.is_some() && operator == user;
                }
            }
        }
        let signed_in = info.backend_state == "Running";
        let funnel_on = routes.iter().any(|r| self.is_app_route(r) && r.funnel);
        let url = match (&info.dns_name, funnel_on) {
            (Some(dns), true) => Some(public_url(dns, cfg.https_port, &cfg.path)),
            _ => None,
        };

        let mut live = self.live();
        if mode == Mode::System && live.access_denied {
            if can_write && signed_in {
                live.access_denied = false;
            } else {
                can_write = false;
            }
        }
        if signed_in {
            live.login_url = None;
        }
        if funnel_on {
            live.want_funnel = false;
            live.enable_url = None;
        }
        let login_url = if signed_in {
            None
        } else {
            live.login_url.clone().or(info.auth_url.clone())
        };
        let step = if funnel_on && signed_in {
            Step::Ready
        } else if !installed {
            Step::Install
        } else if !daemon_running {
            Step::Start
        } else if !can_write {
            Step::Permission
        } else if !signed_in {
            Step::SignIn
        } else {
            Step::Funnel
        };
        let mut problem = live.problem.clone();
        if problem.is_none() && mode == Mode::User && !daemon_running {
            if let Some(exit) = self.inner.supervisor.last_exit() {
                problem = Some(Problem::new(ProblemCode::DaemonExited, exit));
            }
        }
        let helper = if step == Step::Permission {
            live.helper.get_or_insert_with(privilege::find_helper).as_ref().map(|h| h.name())
        } else {
            None
        };
        let version = match mode {
            Mode::User if found.from_download => install::installed_version(&cfg.layout),
            _ => None,
        }
        .or_else(|| info.version.as_ref().map(|v| v.split('-').next().unwrap_or(v).to_string()));
        Status {
            mode,
            step,
            system_installed: found.system_cli.is_some(),
            system_running: found.system_socket.is_some(),
            installed,
            version,
            daemon_running,
            backend_state: (!info.backend_state.is_empty()).then(|| info.backend_state.clone()),
            signed_in,
            login_url,
            enable_url: live.enable_url.clone(),
            machine: info.machine.clone(),
            dns_name: info.dns_name.clone(),
            tailnet: info.tailnet.clone(),
            https_allowed: info.https_allowed,
            funnel_allowed: info.funnel_allowed,
            funnel_on,
            url,
            routes,
            can_write,
            operator_command: (mode == Mode::System && !can_write)
                .then(|| privilege::operator_command(user.as_deref().unwrap_or("$USER"))),
            helper,
            task: live.task.clone(),
            problem,
        }
    }

    fn is_app_route(&self, r: &ServeRoute) -> bool {
        let cfg = &self.inner.cfg;
        r.https_port == cfg.https_port && r.path == cfg.path && localapi::same_target(&r.proxy, &cfg.target)
    }

    /// Funnel was requested while the tailnet did not allow it: once the
    /// node has both capabilities, ask again without a click.
    fn auto_retry(&self, s: &Status) {
        let wanted = {
            let live = self.live();
            live.want_funnel && live.task.is_none()
        };
        if wanted && s.signed_in && !s.funnel_on && s.funnel_allowed && s.https_allowed {
            let _ = self.act(Action::FunnelOn);
        }
    }

    /// Run `action`. Quick ones finish before returning; long ones start a
    /// worker and return `Ok` at once ([`Status::task`] tracks them).
    pub fn act(&self, action: Action) -> Result<(), Problem> {
        let cfg = &self.inner.cfg;
        let layout = &cfg.layout;
        let result = match action {
            Action::Cancel => {
                self.live().cancel.store(true, Ordering::Relaxed);
                Ok(())
            }
            Action::Install => self.job(Task::Installing { done: 0, total: None }, |me, _| {
                install::install(&me.inner.cfg.layout, &mut |done, total| {
                    me.live().task = Some(Task::Installing { done, total });
                })
            }),
            Action::Start => {
                let found = self.scan();
                let daemon = found
                    .user_daemon
                    .ok_or_else(|| Problem::new(ProblemCode::NotReady, "Tailscale is not installed"))?;
                let mut settings = found.settings;
                settings.mode = Some(Mode::User);
                settings.run = true;
                save(layout, &settings)?;
                self.job(Task::Starting, move |me, cancel| {
                    let layout = &me.inner.cfg.layout;
                    me.inner
                        .supervisor
                        .start(layout, &daemon)
                        .map_err(|e| Problem::new(ProblemCode::DaemonExited, e.to_string()))?;
                    let deadline = Instant::now() + Duration::from_secs(20);
                    while Instant::now() < deadline && !cancel.load(Ordering::Relaxed) {
                        if localapi::alive(&layout.socket()) {
                            return Ok(());
                        }
                        std::thread::sleep(Duration::from_millis(200));
                    }
                    Err(Problem::new(
                        ProblemCode::DaemonExited,
                        me.inner.supervisor.last_exit().unwrap_or_else(|| "tailscaled did not answer".into()),
                    ))
                })
            }
            Action::Stop => {
                let mut settings = layout.load_settings();
                settings.run = false;
                save(layout, &settings)?;
                self.inner.supervisor.stop(layout);
                Ok(())
            }
            Action::UsePrivate => {
                let mut settings = layout.load_settings();
                settings.mode = Some(Mode::User);
                save(layout, &settings)
            }
            Action::UseSystem => {
                self.inner.supervisor.stop(layout);
                save(layout, &Settings::default())
            }
            Action::SignIn => {
                let cli = self.ready_cli()?;
                self.job(Task::SigningIn, move |me, cancel| {
                    me.live().login_url = None;
                    cli.watch(&["up"], WAIT_FOR_PERSON, cancel, |line| {
                        if let Some(url) = action_url(line) {
                            me.live().login_url = Some(url);
                        }
                    })?;
                    me.live().login_url = None;
                    Ok(())
                })
            }
            Action::FunnelOn => {
                let cli = self.ready_cli()?;
                self.job(Task::EnablingFunnel, move |me, cancel| me.funnel_on(&cli, cancel))
            }
            Action::FunnelOff => {
                let cli = self.ready_cli()?;
                {
                    let mut live = self.live();
                    live.want_funnel = false;
                    live.enable_url = None;
                }
                self.job(Task::DisablingFunnel, move |me, _| me.funnel_off(&cli))
            }
            Action::Rename { name } => {
                let name = valid_name(&name)?;
                let cli = self.ready_cli()?;
                self.job(Task::Renaming, move |me, cancel| {
                    // A serve config is keyed by the node's DNS name: move the
                    // app's route to the new name.
                    let was_on = me.probe().funnel_on;
                    if was_on {
                        me.funnel_off(&cli)?;
                    }
                    let flag = format!("--hostname={name}");
                    let renamed = cli.run(&["set", &flag], QUICK).map(|_| ());
                    if was_on {
                        // The new DNS name reaches the node after a moment.
                        std::thread::sleep(Duration::from_secs(2));
                        me.funnel_on(&cli, cancel)?;
                    }
                    renamed
                })
            }
            Action::Disconnect => {
                let cli = self.ready_cli()?;
                self.job(Task::Disconnecting, move |_, _| cli.run(&["down"], QUICK).map(|_| ()))
            }
            Action::SignOut => {
                let cli = self.ready_cli()?;
                self.job(Task::SigningOut, move |_, _| cli.run(&["logout"], QUICK).map(|_| ()))
            }
            Action::GrantOperator => {
                let found = self.scan();
                if found.mode != Mode::System {
                    return Err(Problem::new(ProblemCode::NotReady, "not using the system daemon"));
                }
                let cli = self.cli_for(&found).ok_or_else(|| Problem::new(ProblemCode::NotReady, "no tailscale CLI"))?;
                let user = privilege::current_user()
                    .ok_or_else(|| Problem::new(ProblemCode::NotReady, "unknown user"))?;
                let helper = privilege::find_helper().ok_or_else(|| {
                    Problem::new(ProblemCode::NoHelper, privilege::operator_command(&user))
                })?;
                self.live().helper = Some(Some(helper.clone()));
                self.job(Task::Granting, move |me, cancel| {
                    let runner = Cli { program: helper.program.clone(), socket: None };
                    let program = absolute(&cli.program);
                    let socket = cli.socket.as_ref().map(|s| format!("--socket={}", s.display()));
                    let operator = format!("--operator={user}");
                    let mut args: Vec<&str> = helper.args.iter().map(String::as_str).collect();
                    args.push(program.to_str().unwrap_or("tailscale"));
                    if let Some(s) = &socket {
                        args.push(s);
                    }
                    args.extend(["set", &operator]);
                    runner
                        .watch(&args, Duration::from_secs(180), cancel, |_| {})
                        .map_err(|p| Problem::new(ProblemCode::HelperFailed, p.detail))?;
                    me.live().access_denied = false;
                    Ok(())
                })
            }
        };
        self.live().cache = None;
        result
    }

    /// The CLI for the daemon in use, refusing before the daemon runs.
    fn ready_cli(&self) -> Result<Cli, Problem> {
        let found = self.scan();
        let cli = self
            .cli_for(&found)
            .ok_or_else(|| Problem::new(ProblemCode::NotReady, "Tailscale is not installed"))?;
        let socket = cli.socket.clone().unwrap_or_default();
        if !localapi::alive(&socket) {
            return Err(Problem::new(ProblemCode::NotReady, "tailscaled is not running"));
        }
        Ok(cli)
    }

    fn funnel_args(&self, on: bool) -> Vec<String> {
        let cfg = &self.inner.cfg;
        vec![
            "funnel".into(),
            "--bg".into(),
            format!("--https={}", cfg.https_port),
            format!("--set-path={}", cfg.path),
            if on { cfg.target.clone() } else { "off".into() },
        ]
    }

    fn funnel_on(&self, cli: &Cli, cancel: &AtomicBool) -> Result<(), Problem> {
        let args = self.funnel_args(true);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let mut asked = false;
        let result = cli.watch(&args, WAIT_FOR_PERSON, cancel, |line| {
            if let Some(url) = action_url(line) {
                asked = true;
                let mut live = self.live();
                live.enable_url = Some(url);
                live.want_funnel = true;
            }
        });
        // The CLI either waits for the admin and then applies the route, or
        // prints the link and exits; then the next probe that sees the
        // capabilities retries (`auto_retry`).
        if result.is_ok() && !asked {
            let mut live = self.live();
            live.want_funnel = false;
            live.enable_url = None;
        }
        result.map(|_| ())
    }

    fn funnel_off(&self, cli: &Cli) -> Result<(), Problem> {
        let args = self.funnel_args(false);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        cli.run(&args, QUICK).map(|_| ())
    }

    /// Run `work` on a worker thread as `task`; one at a time.
    fn job<F>(&self, task: Task, work: F) -> Result<(), Problem>
    where
        F: FnOnce(&Assistant, &AtomicBool) -> Result<(), Problem> + Send + 'static,
    {
        let cancel = {
            let mut live = self.live();
            if live.task.is_some() {
                return Err(Problem::new(ProblemCode::Busy, format!("{:?}", live.task)));
            }
            live.task = Some(task);
            live.problem = None;
            live.cancel = Arc::new(AtomicBool::new(false));
            live.cache = None;
            live.cancel.clone()
        };
        let me = self.clone();
        std::thread::Builder::new()
            .name("tsassist-job".into())
            .spawn(move || {
                let result = work(&me, &cancel);
                let mut live = me.live();
                live.task = None;
                live.cache = None;
                if let Err(p) = result {
                    if p.code == ProblemCode::AccessDenied {
                        live.access_denied = true;
                    }
                    if !(p.code == ProblemCode::Command && p.detail == "cancelled") {
                        live.problem = Some(p);
                    }
                }
            })
            .map_err(|e| {
                self.live().task = None;
                Problem::new(ProblemCode::Io, e.to_string())
            })?;
        Ok(())
    }

    /// Wait until no action runs (tests, app shutdown).
    pub fn wait_idle(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if self.live().task.is_none() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }
}

fn save(layout: &Layout, settings: &Settings) -> Result<(), Problem> {
    layout
        .save_settings(settings)
        .map_err(|e| Problem::new(ProblemCode::Io, e.to_string()))
}

fn absolute(program: &Path) -> PathBuf {
    if program.is_absolute() {
        program.to_path_buf()
    } else {
        find_program(&program.to_string_lossy()).unwrap_or_else(|| program.to_path_buf())
    }
}

/// `https://<dns>` (+ `:port` unless 443, + the path unless `/`).
pub fn public_url(dns: &str, port: u16, path: &str) -> String {
    let mut url = format!("https://{dns}");
    if port != 443 {
        url.push_str(&format!(":{port}"));
    }
    if path != "/" {
        url.push_str(path);
    }
    url
}

/// A machine name Tailscale accepts as a DNS label: letters, digits and
/// hyphens, 1 to 63 characters, no hyphen at either end. Lowercased.
pub fn valid_name(name: &str) -> Result<String, Problem> {
    let name = name.trim().to_ascii_lowercase();
    let ok = !name.is_empty()
        && name.len() <= 63
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        && !name.starts_with('-')
        && !name.ends_with('-');
    if ok {
        Ok(name)
    } else {
        Err(Problem::new(ProblemCode::InvalidName, name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offline(dir: &Path) -> Config {
        let mut cfg = Config::new(dir.join("ts"), 8080);
        cfg.system_sockets = vec![dir.join("no-system.sock")];
        cfg.use_system_binaries = false;
        cfg
    }

    #[test]
    fn urls_and_names() {
        assert_eq!(public_url("a.ts.net", 443, "/"), "https://a.ts.net");
        assert_eq!(public_url("a.ts.net", 8443, "/s"), "https://a.ts.net:8443/s");
        assert_eq!(valid_name(" My-Box ").unwrap(), "my-box");
        for bad in ["", "-a", "a-", "a b", "é", &"x".repeat(64)] {
            assert!(valid_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn empty_machine_starts_at_install_in_user_mode() {
        let dir = tempfile::tempdir().unwrap();
        let a = Assistant::new(offline(dir.path()));
        let s = a.status();
        assert_eq!(s.mode, Mode::User);
        assert_eq!(s.step, Step::Install);
        assert!(!s.installed && !s.daemon_running && !s.signed_in);
        assert_eq!(a.act(Action::SignIn).unwrap_err().code, ProblemCode::NotReady);
        assert_eq!(a.act(Action::Start).unwrap_err().code, ProblemCode::NotReady);
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(json["step"], "install");
        assert_eq!(json["mode"], "user");
    }

    #[test]
    fn installed_binaries_lead_to_start() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = offline(dir.path());
        std::fs::create_dir_all(cfg.layout.bin_dir()).unwrap();
        for p in [cfg.layout.cli_bin(), cfg.layout.daemon_bin()] {
            std::fs::write(&p, "#!/bin/sh\nexit 1\n").unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let a = Assistant::new(cfg);
        let s = a.status();
        assert_eq!(s.step, Step::Start);
        assert!(s.installed);
    }

    #[test]
    fn mode_choice_is_saved() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = offline(dir.path());
        let a = Assistant::new(cfg.clone());
        a.act(Action::UsePrivate).unwrap();
        assert_eq!(cfg.layout.load_settings().mode, Some(Mode::User));
        a.act(Action::UseSystem).unwrap();
        assert_eq!(cfg.layout.load_settings(), Settings::default());
    }

    #[test]
    fn one_job_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let a = Assistant::new(offline(dir.path()));
        a.job(Task::Starting, |_, cancel| {
            while !cancel.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(Problem::new(ProblemCode::Command, "cancelled"))
        })
        .unwrap();
        assert_eq!(a.status().task, Some(Task::Starting));
        assert_eq!(a.job(Task::Renaming, |_, _| Ok(())).unwrap_err().code, ProblemCode::Busy);
        a.act(Action::Cancel).unwrap();
        assert!(a.wait_idle(Duration::from_secs(2)));
        assert_eq!(a.refresh().problem, None, "a cancel is not a problem");
    }
}
