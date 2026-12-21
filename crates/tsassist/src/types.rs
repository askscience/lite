//! The public state model: which daemon is driven, the step the setup is at,
//! the actions a UI can request and the problems it may have to show.

use serde::{Deserialize, Serialize};

/// Which `tailscaled` the assistant drives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// The machine's own Tailscale (a root daemon on the system socket).
    System,
    /// A private daemon the app runs as the user, in userspace networking
    /// mode, with its own state directory and socket.
    User,
}

/// The setup steps, in order. [`Status::step`] is the first one not done.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// The Tailscale programs are missing: [`Action::Install`].
    Install,
    /// The daemon is not running: [`Action::Start`].
    Start,
    /// System mode only: this user may not change the system daemon's
    /// settings ([`Action::GrantOperator`] or [`Action::UsePrivate`]).
    Permission,
    /// Not signed in, or disconnected: [`Action::SignIn`].
    SignIn,
    /// Signed in, the app is not on Funnel yet: [`Action::FunnelOn`].
    Funnel,
    /// The app is public at [`Status::url`].
    Ready,
}

impl Step {
    /// Every step, in the order a UI lists them.
    pub const ALL: [Step; 6] = [
        Step::Install,
        Step::Start,
        Step::Permission,
        Step::SignIn,
        Step::Funnel,
        Step::Ready,
    ];

    /// Stable lowercase name (the serde name), for i18n keys and logs.
    pub fn as_str(self) -> &'static str {
        match self {
            Step::Install => "install",
            Step::Start => "start",
            Step::Permission => "permission",
            Step::SignIn => "sign_in",
            Step::Funnel => "funnel",
            Step::Ready => "ready",
        }
    }
}

/// Something the UI asks for. Long actions return at once and run on a
/// worker thread; [`Status::task`] shows them, [`Status::problem`] reports
/// how they ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Action {
    /// Download the pinned official static tarball, verify, unpack.
    Install,
    /// Start the private daemon (user mode) and keep it running.
    Start,
    /// Stop the private daemon and do not start it with the app any more.
    Stop,
    /// `tailscale up`: capture the login URL ([`Status::login_url`]), then
    /// wait for the sign-in to finish. Also reconnects after `Disconnect`.
    SignIn,
    /// Stop a running sign-in, Funnel or grant wait.
    Cancel,
    /// `tailscale set --hostname`. The app's Funnel route is re-applied
    /// under the new name.
    Rename { name: String },
    /// Put the app on Funnel. When the tailnet has to allow Funnel or HTTPS
    /// first, [`Status::enable_url`] is set and the request continues by
    /// itself once the admin allows it.
    FunnelOn,
    /// Take the app off Funnel.
    FunnelOff,
    /// `tailscale down`: stay signed in, go offline.
    Disconnect,
    /// `tailscale logout`.
    SignOut,
    /// System mode: make this user the daemon's operator through a privileged
    /// helper found at runtime (pkexec, doas, sudo).
    GrantOperator,
    /// Use a private user-level daemon even though a system one runs.
    UsePrivate,
    /// Go back to the system daemon (stops the private one).
    UseSystem,
}

/// A long action in progress.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Task {
    Installing { done: u64, total: Option<u64> },
    Starting,
    SigningIn,
    EnablingFunnel,
    DisablingFunnel,
    Renaming,
    Disconnecting,
    SigningOut,
    Granting,
}

/// Why something did not work. `code` is for the UI (translated text);
/// `detail` is the raw message (CLI output, I/O error) for a hint line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Problem {
    pub code: ProblemCode,
    pub detail: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProblemCode {
    /// No official tarball for this CPU.
    UnsupportedArch,
    Download,
    /// The tarball's SHA-256 is not the pinned one.
    Checksum,
    Unpack,
    /// The private daemon exited (see the log next to its state).
    DaemonExited,
    /// The system daemon refused a change: the user is not its operator.
    AccessDenied,
    /// No pkexec, doas or sudo that can run without a terminal.
    NoHelper,
    HelperFailed,
    /// A `tailscale` command failed; `detail` has its output.
    Command,
    Timeout,
    /// Another action is still running.
    Busy,
    InvalidName,
    /// The action does not apply in the current state.
    NotReady,
    Io,
}

impl Problem {
    pub fn new(code: ProblemCode, detail: impl Into<String>) -> Self {
        Self { code, detail: detail.into() }
    }
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.detail.is_empty() {
            write!(f, "{:?}", self.code)
        } else {
            write!(f, "{:?}: {}", self.code, self.detail)
        }
    }
}

impl std::error::Error for Problem {}

/// One `tailscale serve`/`funnel` handler from the daemon's serve config.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ServeRoute {
    /// The HTTPS port on the node (443, 8443, 10000).
    pub https_port: u16,
    /// Mount path, `/` for the root.
    pub path: String,
    /// Where it forwards, as the daemon stores it (`http://127.0.0.1:8080`).
    pub proxy: String,
    /// Reachable from the internet (Funnel), not only the tailnet.
    pub funnel: bool,
}

/// Everything a UI needs to draw the assistant. Cheap to clone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Status {
    pub mode: Mode,
    /// The first step not done.
    pub step: Step,
    /// A `tailscale` CLI is installed system-wide.
    pub system_installed: bool,
    /// A system daemon answers on its socket.
    pub system_running: bool,
    /// The programs this mode needs are present.
    pub installed: bool,
    /// Version of the CLI the assistant runs, when known.
    pub version: Option<String>,
    pub daemon_running: bool,
    /// The daemon's raw `BackendState` (`NeedsLogin`, `Stopped`, `Running`, …).
    pub backend_state: Option<String>,
    pub signed_in: bool,
    /// Open this to sign in (from `tailscale up` or the daemon's `AuthURL`).
    pub login_url: Option<String>,
    /// Open this to allow Funnel/HTTPS for the tailnet.
    pub enable_url: Option<String>,
    /// The machine name in the tailnet.
    pub machine: Option<String>,
    /// MagicDNS name, without the trailing dot (`box.tail1234.ts.net`).
    pub dns_name: Option<String>,
    pub tailnet: Option<String>,
    /// The tailnet lets this node get `*.ts.net` certificates.
    pub https_allowed: bool,
    /// The tailnet lets this node use Funnel.
    pub funnel_allowed: bool,
    /// The app's own route is on Funnel.
    pub funnel_on: bool,
    /// The app's public URL while [`Status::funnel_on`].
    pub url: Option<String>,
    /// Every serve/funnel route the daemon has.
    pub routes: Vec<ServeRoute>,
    /// System mode: this user can change the daemon's settings.
    pub can_write: bool,
    /// The command a user can run once to become the operator.
    pub operator_command: Option<String>,
    /// The privileged helper [`Action::GrantOperator`] would use.
    pub helper: Option<String>,
    pub task: Option<Task>,
    pub problem: Option<Problem>,
}
