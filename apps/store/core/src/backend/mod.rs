//! The package backends, chosen at run time by what the system bus offers:
//!
//! - **PackageKit** (`org.freedesktop.PackageKit`): Debian, Ubuntu, Fedora,
//!   openSUSE, Arch and most others; it speaks to apt, dnf, zypper, pacman.
//! - **apk-polkit-rs** (`dev.Cogitri.apkPolkit2`): Alpine's D-Bus service for
//!   apk, the one GNOME Software uses there.
//! - **none**: no package service. Lite's own apps (static programs) can still
//!   be installed for this user alone, from Lite's repository
//!   ([`user`]); everything else says what to install.
//!
//! Every privileged call goes through polkit: the service asks polkit, polkit
//! asks the session's agent (`lite-polkit-agent`) for the password.

pub mod apk;
pub mod packagekit;
pub mod user;

use std::collections::HashMap;

/// Which backend runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    PackageKit,
    Apk,
    User,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::PackageKit => "packagekit",
            Kind::Apk => "apk-polkit-rs",
            Kind::User => "user",
        }
    }
}

/// What a running operation is doing now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Stage {
    #[default]
    Starting,
    Waiting,
    Authorizing,
    Resolving,
    Downloading,
    Installing,
    Removing,
    Updating,
    Refreshing,
    Finishing,
}

impl Stage {
    pub fn key(self) -> &'static str {
        match self {
            Stage::Starting => "starting",
            Stage::Waiting => "waiting",
            Stage::Authorizing => "authorizing",
            Stage::Resolving => "resolving",
            Stage::Downloading => "downloading",
            Stage::Installing => "installing",
            Stage::Removing => "removing",
            Stage::Updating => "updating",
            Stage::Refreshing => "refreshing",
            Stage::Finishing => "finishing",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Progress {
    /// 0..=100, `None` while unknown.
    pub percent: Option<u8>,
    pub stage: Stage,
    /// Whether the operation can still be cancelled.
    pub can_cancel: bool,
    /// The package being worked on, when known.
    pub item: String,
}

/// A package as the backend knows it.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Package {
    pub name: String,
    pub version: String,
    pub summary: String,
    pub description: String,
    pub url: String,
    pub license: String,
    /// Download size in bytes (0 unknown).
    pub size: u64,
    /// Size on disk once installed (0 unknown).
    pub installed_size: u64,
    pub installed: bool,
}

/// An update waiting.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Update {
    pub name: String,
    pub from: String,
    pub to: String,
    pub size: u64,
}

/// What an operation's progress callback answers: keep going or cancel.
pub type OnProgress<'a> = &'a mut dyn FnMut(&Progress) -> bool;

/// A failure: `cancelled` when the user stopped it or refused the password;
/// `code` names failures the store explains in its own words
/// ([`NO_AGENT`], [`AUTH_TIMEOUT`]; empty otherwise).
#[derive(Clone, Debug, PartialEq)]
pub struct OpError {
    pub message: String,
    pub cancelled: bool,
    pub code: &'static str,
}

/// No polkit agent could ask the password (see [`crate::agent`]).
pub const NO_AGENT: &str = "no-agent";
/// The password was asked but never given within [`AUTH_MAX`].
pub const AUTH_TIMEOUT: &str = "auth-timeout";
/// A package of the list could not be fetched: the list may be out of date.
pub const STALE_LIST: &str = "stale-list";

/// How long an operation waits for the password before giving up.
pub const AUTH_MAX: std::time::Duration = std::time::Duration::from_secs(300);

/// How long an operation waits in "authorizing" while no agent runs before it
/// says so (polkit itself fails at once; this covers a service that waits).
/// `LITE_STORE_NO_AGENT_SECS` changes it (tests).
pub fn no_agent_wait() -> std::time::Duration {
    std::time::Duration::from_secs(std::env::var("LITE_STORE_NO_AGENT_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(8))
}

impl OpError {
    pub fn new(message: impl Into<String>) -> OpError {
        OpError { message: message.into(), cancelled: false, code: "" }
    }

    pub fn cancelled() -> OpError {
        OpError { message: "cancelled".into(), cancelled: true, code: "" }
    }

    pub fn no_agent() -> OpError {
        OpError { message: "no polkit authentication agent is running in this session".into(), cancelled: false, code: NO_AGENT }
    }

    pub fn auth_timeout() -> OpError {
        OpError { message: "the password was not given in time".into(), cancelled: false, code: AUTH_TIMEOUT }
    }

    /// polkit refused: a missing agent when that is the reason, else the
    /// user dismissed the prompt (`cancelled`) or the error as it came.
    pub fn refused(message: String, cancelled: bool) -> OpError {
        if crate::agent::state() == crate::agent::State::Missing {
            return OpError::no_agent();
        }
        OpError { message, cancelled, code: "" }
    }
}

impl std::fmt::Display for OpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

pub type OpResult<T> = Result<T, OpError>;

pub trait Backend: Send {
    fn kind(&self) -> Kind;
    /// A short description for the store's About line ("PackageKit 1.3 · apt").
    fn describe(&mut self) -> String;
    /// Installed packages: name -> version.
    fn installed(&mut self) -> OpResult<HashMap<String, String>>;
    /// Updates waiting (as of the last refresh).
    fn updates(&mut self) -> OpResult<Vec<Update>>;
    /// Packages whose name or summary matches (the search when no AppStream
    /// data exists).
    fn search(&mut self, terms: &str) -> OpResult<Vec<Package>>;
    /// Size, version and description of packages by name.
    fn details(&mut self, names: &[String]) -> OpResult<Vec<Package>>;
    fn install(&mut self, names: &[String], progress: OnProgress) -> OpResult<()>;
    fn remove(&mut self, names: &[String], progress: OnProgress) -> OpResult<()>;
    /// Updates `names`, or everything when empty.
    fn update(&mut self, names: &[String], progress: OnProgress) -> OpResult<()>;
    /// Fetches the repositories' package lists again.
    fn refresh(&mut self, progress: OnProgress) -> OpResult<()>;
    /// Whether the backend can install anything (`false`: only Lite's apps).
    fn system_wide(&self) -> bool {
        true
    }
}

/// What the system offers, found once at start (a few D-Bus calls).
pub fn detect() -> Box<dyn Backend> {
    if let Ok(mut c) = crate::bus::Conn::system() {
        if c.can_reach(packagekit::NAME) {
            if let Ok(b) = packagekit::PackageKit::new(c) {
                return Box::new(b);
            }
        } else if c.can_reach(apk::NAME) {
            return Box::new(apk::Apk::new(c, std::path::PathBuf::from("/")));
        }
    }
    Box::new(user::User::new(user::User::default_home()))
}

/// What to install so the store can install system packages, from what the
/// system looks like (no package manager is run).
pub fn missing_hint(root: &std::path::Path) -> &'static str {
    if root.join("etc/apk").is_dir() {
        "apk"
    } else if root.join("etc/apt").is_dir() {
        "apt"
    } else if root.join("etc/dnf").is_dir() || root.join("etc/yum.repos.d").is_dir() {
        "dnf"
    } else if root.join("etc/zypp").is_dir() {
        "zypper"
    } else if root.join("etc/pacman.conf").is_file() {
        "pacman"
    } else {
        "other"
    }
}
