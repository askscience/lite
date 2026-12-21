//! For apps that publish a local port (lite-files' share gate): read the
//! tailnet, put the port on Funnel, take it off, show the Settings page.
//!
//! The daemon used is the one the Settings page set up: the machine's own
//! Tailscale when it runs, otherwise Lite's private copy. Nothing here
//! installs, starts or signs in: when Tailscale is not ready, the app says so
//! and offers [`open_settings`].

use std::time::{Duration, Instant};

use tsassist::{Action, Problem, ProblemCode, Status};

use crate::Target;

/// The tailnet as an app needs to know it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tailnet {
    /// No Tailscale programs (none on the machine, no private copy).
    Missing,
    /// Installed, its daemon is not running.
    NotRunning,
    /// Running, not signed in or disconnected.
    Down,
    /// Signed in, with this node's MagicDNS name (`box.tail1234.ts.net`).
    Ready { dns_name: String },
}

/// A port put on Funnel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Published {
    /// Public at this `https://` URL.
    On(String),
    /// The tailnet must allow Funnel (or HTTPS) first: the tailnet admin
    /// opens this link. The request keeps waiting in the calling process (up
    /// to 15 minutes) and turns Funnel on by itself once it is allowed.
    NeedsApproval(String),
}

/// The assistant's full state for `target` (LocalAPI reads only).
pub fn status(target: Option<&Target>) -> Status {
    crate::assistant(target).refresh()
}

/// The tailnet state, read-only.
pub fn tailnet() -> Tailnet {
    let s = status(None);
    if !s.installed {
        Tailnet::Missing
    } else if !s.daemon_running {
        Tailnet::NotRunning
    } else if !s.signed_in {
        Tailnet::Down
    } else {
        Tailnet::Ready { dns_name: s.dns_name.unwrap_or_default() }
    }
}

/// The public URL of `target` when it is on Funnel.
pub fn published_url(target: &Target) -> Option<String> {
    status(Some(target)).url
}

/// Put `target` on Funnel; waits up to `wait` for the answer.
///
/// Errors: `NotReady` (Tailscale not set up or not signed in: offer
/// [`open_settings`]), `AccessDenied` (the machine's Tailscale needs the
/// operator permission, given on the Settings page), `Timeout`, `Command`
/// (the CLI's own message in `detail`).
pub fn publish(target: &Target, wait: Duration) -> Result<Published, Problem> {
    let a = crate::assistant(Some(target));
    let s = a.refresh();
    if let (true, Some(url)) = (s.funnel_on, s.url.clone()) {
        return Ok(Published::On(url));
    }
    if !s.signed_in {
        return Err(Problem::new(ProblemCode::NotReady, "Tailscale is not signed in"));
    }
    a.act(Action::FunnelOn)?;
    let deadline = Instant::now() + wait;
    let mut settled = 0;
    loop {
        std::thread::sleep(Duration::from_millis(250));
        let s = a.refresh();
        if let (true, Some(url)) = (s.funnel_on, s.url.clone()) {
            return Ok(Published::On(url));
        }
        if let Some(url) = s.enable_url {
            return Ok(Published::NeedsApproval(url));
        }
        if s.task.is_none() {
            if let Some(p) = s.problem {
                return Err(p);
            }
            // Done without the route showing yet: give the daemon a moment.
            settled += 1;
            if settled > 8 {
                return Err(Problem::new(ProblemCode::Command, "Funnel did not turn on"));
            }
        }
        if Instant::now() >= deadline {
            return Err(Problem::new(ProblemCode::Timeout, "Funnel did not answer in time"));
        }
    }
}

/// Take `target` off Funnel (nothing when it is not on).
pub fn unpublish(target: &Target) -> Result<(), Problem> {
    let a = crate::assistant(Some(target));
    if !a.refresh().funnel_on {
        return Ok(());
    }
    a.act(Action::FunnelOff)?;
    if !a.wait_idle(Duration::from_secs(40)) {
        return Err(Problem::new(ProblemCode::Timeout, "Funnel did not answer in time"));
    }
    match a.refresh().problem {
        Some(p) => Err(p),
        None => Ok(()),
    }
}

/// Open Settings on the Tailscale page; with `target`, the page has the
/// Funnel switch for that port.
pub fn open_settings(target: Option<&Target>) {
    let msg = match target {
        Some(t) => format!("tailscale {}", t.arg()),
        None => "tailscale".into(),
    };
    lite_core::bus::send_or_start(lite_core::bus::SETTINGS, &msg);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_root_is_missing_and_cannot_publish() {
        let _g = crate::controller::tests::ENV.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        std::env::set_var("LITE_TAILSCALE_DIR", dir.path().join("ts"));
        std::env::set_var("LITE_TAILSCALE_SYSTEM_SOCKETS", "");
        std::env::set_var("LITE_TAILSCALE_SYSTEM_BINARIES", "0");
        assert_eq!(tailnet(), Tailnet::Missing);
        let t = Target::new(4242, 8443);
        assert_eq!(publish(&t, Duration::from_secs(1)).unwrap_err().code, ProblemCode::NotReady);
        assert_eq!(published_url(&t), None);
        unpublish(&t).unwrap();
    }
}
