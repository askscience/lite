//! Tailscale for Lite: LiteAura's distro-neutral setup assistant
//! ([`tsassist`], copied to `crates/tsassist`) with Lite's paths and process
//! model.
//!
//! * **Where.** The private Tailscale (downloaded binaries, node state,
//!   socket, log, `assist.json`) lives in `$XDG_DATA_HOME/lite/tailscale`
//!   (`~/.local/share/lite/tailscale`); `LITE_TAILSCALE_DIR` moves it.
//! * **Who runs the private daemon.** Not the Settings window: a small
//!   supervisor process, `lite-settings --tailscale-daemon` ([`daemon`]),
//!   started by the Settings page when the user presses Start and by the
//!   session (`exec lite-settings --tailscale-daemon` in the sway config) while
//!   the user wants it on. It quits at once otherwise. No systemd, no OpenRC.
//! * **The page.** [`Controller`] is what the Settings page drives: the
//!   assistant's status and actions, with Start, Stop and the mode switches
//!   routed through the supervisor process.
//! * **Other apps.** [`publish`] puts a local port on Funnel through whichever
//!   daemon is in use (the machine's or Lite's private one), [`status`] and
//!   [`tailnet`] read the state, [`open_settings`] shows the page (with the
//!   app's port, so its Funnel switch is there).
//!
//! Every call blocks (LocalAPI reads take milliseconds; CLI commands up to
//! their timeout): call them from a worker thread, never from a paint.

use std::path::PathBuf;

pub use tsassist::{self, Action, Mode, Problem, ProblemCode, ServeRoute, Status, Step, Task};
use tsassist::{Assistant, Config, Layout};

pub mod daemon;
mod controller;
mod publish;

pub use controller::Controller;
pub use publish::{open_settings, publish, published_url, status, tailnet, unpublish, Published, Tailnet};

/// The Funnel ports Tailscale allows.
pub const FUNNEL_PORTS: [u16; 3] = [443, 8443, 10000];

/// The private Tailscale's root: `LITE_TAILSCALE_DIR`, else
/// `$XDG_DATA_HOME/lite/tailscale`.
pub fn root() -> PathBuf {
    std::env::var_os("LITE_TAILSCALE_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| lite_core::paths::data_dir("tailscale"))
}

pub fn layout() -> Layout {
    Layout::new(root())
}

/// A local port an app publishes, and where it shows on the node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// The app's port on 127.0.0.1.
    pub port: u16,
    /// The node's HTTPS port: 443, 8443 or 10000.
    pub https_port: u16,
    /// Mount path, `/` for the root.
    pub path: String,
}

impl Target {
    /// `127.0.0.1:<port>` at `https://<node>:<https_port>/`.
    pub fn new(port: u16, https_port: u16) -> Target {
        Target { port, https_port, path: "/".into() }
    }

    /// Reads `PORT[:HTTPS_PORT][/PATH]` (`4242:8443`, `8080/app`); the HTTPS
    /// port is 443 when left out and must be one Funnel allows.
    pub fn parse(s: &str) -> Option<Target> {
        let s = s.trim();
        let (ports, path) = match s.find('/') {
            Some(i) => (&s[..i], s[i..].to_string()),
            None => (s, "/".to_string()),
        };
        let (port, https) = match ports.split_once(':') {
            Some((a, b)) => (a.parse().ok()?, b.parse().ok()?),
            None => (ports.parse().ok()?, 443),
        };
        if port == 0 || !FUNNEL_PORTS.contains(&https) || path.contains(char::is_whitespace) {
            return None;
        }
        Some(Target { port, https_port: https, path })
    }

    /// The text [`Target::parse`] reads back.
    pub fn arg(&self) -> String {
        let mut s = format!("{}:{}", self.port, self.https_port);
        if self.path != "/" {
            s.push_str(&self.path);
        }
        s
    }
}

/// The assistant's configuration for Lite, for `target` (or for no app: the
/// page then shows the tailnet without a Funnel switch of its own).
///
/// Two variables exist for tests, so they never meet the machine's Tailscale:
/// `LITE_TAILSCALE_SYSTEM_SOCKETS` (colon-separated; empty = look for no
/// system daemon) and `LITE_TAILSCALE_SYSTEM_BINARIES=0` (never run the
/// distro's `tailscaled` in user mode: the Install step downloads).
pub fn config(target: Option<&Target>) -> Config {
    let mut cfg = Config::new(root(), target.map_or(0, |t| t.port));
    if let Some(t) = target {
        cfg.https_port = t.https_port;
        cfg.path = t.path.clone();
    }
    if let Some(list) = std::env::var_os("LITE_TAILSCALE_SYSTEM_SOCKETS") {
        cfg.system_sockets = std::env::split_paths(&list).filter(|p| !p.as_os_str().is_empty()).collect();
    }
    if std::env::var_os("LITE_TAILSCALE_SYSTEM_BINARIES").is_some_and(|v| v == "0") {
        cfg.use_system_binaries = false;
    }
    cfg
}

/// An assistant for `target` with Lite's configuration.
pub fn assistant(target: Option<&Target>) -> Assistant {
    Assistant::new(config(target))
}

/// The user wants the private daemon running (chose it and pressed Start).
pub fn wanted() -> bool {
    let s = layout().load_settings();
    s.mode == Some(Mode::User) && s.run
}

/// The address a route is reachable at: `https://<dns>[:port][path]`.
pub fn route_url(dns: &str, r: &ServeRoute) -> String {
    tsassist::public_url(dns, r.https_port, &r.path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_read_back() {
        assert_eq!(Target::parse("4242"), Some(Target::new(4242, 443)));
        assert_eq!(Target::parse("4242:8443"), Some(Target::new(4242, 8443)));
        let t = Target::parse("8080:10000/app").unwrap();
        assert_eq!((t.port, t.https_port, t.path.as_str()), (8080, 10000, "/app"));
        assert_eq!(Target::parse(&t.arg()), Some(t));
        assert_eq!(Target::new(4242, 443).arg(), "4242:443");
        for bad in ["", "0", "x", "4242:80", "4242:8443/a b", "70000"] {
            assert_eq!(Target::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn config_follows_the_target() {
        let cfg = config(Some(&Target::new(4242, 8443)));
        assert_eq!(cfg.target, "http://127.0.0.1:4242");
        assert_eq!(cfg.https_port, 8443);
        assert_eq!(cfg.path, "/");
        assert!(config(None).target.ends_with(":0"));
    }

    #[test]
    fn route_urls() {
        let r = ServeRoute { https_port: 8443, path: "/".into(), proxy: "http://127.0.0.1:4242".into(), funnel: true };
        assert_eq!(route_url("box.tail1.ts.net", &r), "https://box.tail1.ts.net:8443");
    }
}
