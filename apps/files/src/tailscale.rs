//! Tailscale Funnel, the one place Files talks to Tailscale.
//!
//! Backed by lite-tailscale (the shared setup assistant): the daemon used is
//! the one Settings › Remote › Tailscale set up, the machine's own Tailscale
//! or Lite's private copy. Files never installs, starts or signs in: when
//! Tailscale is not ready, the share settings say so and point to that page.

use std::time::Duration;

use lite_tailscale::{Published, Tailnet, Target};

/// The public HTTPS port Funnel serves the share gate on. Funnel allows 443,
/// 8443 and 10000; LiteAura keeps 443 for itself, and a machine may run both.
pub const FUNNEL_PORT: u16 = 8443;

/// What Tailscale can do for Funnel on this machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tailscale {
    /// No Tailscale programs (none on the machine, no private copy).
    Missing,
    /// Installed, but its daemon is not running.
    NotRunning,
    /// The daemon runs but is not signed in or connected.
    Down,
    /// Connected, with this node's MagicDNS name.
    Ready(String),
}

impl Tailscale {
    pub fn installed(&self) -> bool {
        *self != Tailscale::Missing
    }
}

/// The tailnet state (read-only; changes nothing).
pub fn status() -> Tailscale {
    match lite_tailscale::tailnet() {
        Tailnet::Missing => Tailscale::Missing,
        Tailnet::NotRunning => Tailscale::NotRunning,
        Tailnet::Down => Tailscale::Down,
        Tailnet::Ready { dns_name } if !dns_name.is_empty() => Tailscale::Ready(dns_name),
        Tailnet::Ready { .. } => Tailscale::Down,
    }
}

pub fn funnel_url(hostname: &str) -> String {
    format!("https://{hostname}:{FUNNEL_PORT}/")
}

/// Turn the :8443 Funnel to `port` (the share gate) on or off.
///
/// When the tailnet must allow Funnel first, the error is the approval link
/// (callers show any `login.tailscale.com` text as a link to open).
pub fn funnel(port: u16, on: bool) -> Result<(), String> {
    let target = Target::new(port, FUNNEL_PORT);
    if !on {
        return lite_tailscale::unpublish(&target).map_err(|p| p.to_string());
    }
    match lite_tailscale::publish(&target, Duration::from_secs(30)) {
        Ok(Published::On(_)) => Ok(()),
        Ok(Published::NeedsApproval(link)) => Err(link),
        Err(p) => Err(p.to_string()),
    }
}

/// Opens Settings on the Tailscale page, where it is set up.
pub fn open_settings() {
    lite_tailscale::open_settings(None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn funnel_url_uses_the_share_port() {
        assert_eq!(funnel_url("box.ts.net"), "https://box.ts.net:8443/");
    }
}
