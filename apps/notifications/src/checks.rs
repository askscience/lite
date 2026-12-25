//! Background checks that end in a notification, run by the daemon so no app
//! has to stay running for them: each is a short command of an app
//! (`lite-store --check-updates`, `lite-contacts --check-birthdays`) started
//! a while after login and then again at its interval. The command looks,
//! posts its notification to this daemon if there is news, and quits.
//!
//! Between runs the daemon sleeps (its poll loop wakes at the next due time,
//! no timer ticking meanwhile). A check that only saves the user a click
//! (updates) is skipped while the machine saves energy
//! ([`lite_sys::power::saving`]) and tried again an hour later. A command
//! that is not installed is skipped.
//!
//! `LITE_NOTIFY_CHECKS=off` turns them off (tests, screenshots);
//! `LITE_NOTIFY_CHECK_DELAY=<seconds>` sets the first delay.

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub struct Check {
    pub name: &'static str,
    pub argv: &'static [&'static str],
    /// After login.
    pub first: Duration,
    pub every: Duration,
    /// Skipped while the machine saves energy.
    pub optional: bool,
}

/// What runs: Store's update check every six hours, Contacts' birthdays
/// every hour (it announces each birthday once, from 8:00).
pub const CHECKS: &[Check] = &[
    Check { name: "updates", argv: &["lite-store", "--check-updates"], first: Duration::from_secs(180), every: Duration::from_secs(6 * 3600), optional: true },
    Check { name: "birthdays", argv: &["lite-contacts", "--check-birthdays"], first: Duration::from_secs(60), every: Duration::from_secs(3600), optional: false },
];

const SAVING_RETRY: Duration = Duration::from_secs(3600);

pub struct Checks {
    due: Vec<Instant>,
    running: Vec<Child>,
    on: bool,
    packages: PackageWatch,
}

/// How often the package databases are looked at, while an updates notification is up.
const PACKAGES_EVERY: Duration = Duration::from_secs(30);

/// Tells when an installation or update has happened and settled.
#[derive(Default)]
struct PackageWatch {
    /// None while nothing is watched.
    next: Option<Instant>,
    seen: u64,
    moving: bool,
}

impl PackageWatch {
    /// `stamp` as [`lite_sys::packages::changed`] gives it: true once, after it changed
    /// and then stayed the same for one look.
    fn settled(&mut self, stamp: u64) -> bool {
        if stamp != self.seen {
            (self.seen, self.moving) = (stamp, true);
            return false;
        }
        std::mem::take(&mut self.moving)
    }
}

/// Whether `prog` is on the `PATH`.
fn installed(prog: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(prog).is_file()))
}

impl Checks {
    pub fn new() -> Checks {
        let on = std::env::var("LITE_NOTIFY_CHECKS").map_or(true, |v| v != "off" && v != "0");
        let delay = std::env::var("LITE_NOTIFY_CHECK_DELAY").ok().and_then(|v| v.parse().ok()).map(Duration::from_secs);
        let now = Instant::now();
        Checks { due: CHECKS.iter().map(|c| now + delay.unwrap_or(c.first)).collect(), running: Vec::new(), on, packages: PackageWatch::default() }
    }

    /// How long until the next check (or a running one may have ended).
    pub fn wake_in(&self, now: Instant) -> Option<Duration> {
        if !self.on {
            return None;
        }
        let next = self.due.iter().chain(&self.packages.next).min().map(|t| t.saturating_duration_since(now));
        // A running check is reaped within a few seconds of its end.
        if self.running.is_empty() {
            next
        } else {
            Some(next.map_or(Duration::from_secs(5), |n| n.min(Duration::from_secs(5))))
        }
    }

    /// While the updates notification is up (`outstanding`), a change of the installed
    /// packages runs the check again, so it does not go on offering what is installed.
    pub fn watch_packages(&mut self, now: Instant, outstanding: bool) {
        if !self.on || !outstanding {
            self.packages = PackageWatch::default();
            return;
        }
        match self.packages.next {
            // The notification just came up: what is installed now is the start.
            None => (self.packages.seen, self.packages.next) = (lite_sys::packages::changed(), Some(now + PACKAGES_EVERY)),
            Some(at) if at <= now => {
                self.packages.next = Some(now + PACKAGES_EVERY);
                if self.packages.settled(lite_sys::packages::changed()) {
                    if let Some(i) = CHECKS.iter().position(|c| c.name == "updates") {
                        self.spawn(&CHECKS[i]);
                        self.due[i] = now + CHECKS[i].every;
                    }
                }
            }
            Some(_) => {}
        }
    }

    fn spawn(&mut self, c: &Check) {
        if !installed(c.argv[0]) {
            return;
        }
        match Command::new(c.argv[0]).args(&c.argv[1..]).stdin(Stdio::null()).stdout(Stdio::null()).spawn() {
            Ok(child) => self.running.push(child),
            Err(e) => eprintln!("lite-notifications: the {} check: {e}", c.name),
        }
    }

    /// Runs what is due; reaps what ended.
    pub fn run_due(&mut self, now: Instant) {
        self.running.retain_mut(|c| !matches!(c.try_wait(), Ok(Some(_)) | Err(_)));
        if !self.on {
            return;
        }
        let mut saving: Option<bool> = None;
        for (i, c) in CHECKS.iter().enumerate() {
            if self.due[i] > now {
                continue;
            }
            if c.optional && *saving.get_or_insert_with(lite_sys::power::saving) {
                self.due[i] = now + SAVING_RETRY;
                continue;
            }
            self.due[i] = now + c.every;
            self.spawn(c);
        }
    }

    /// Runs check `name` now (the `check <name>` message).
    pub fn run_now(&mut self, name: &str, now: Instant) {
        if let Some(i) = CHECKS.iter().position(|c| c.name == name) {
            self.due[i] = now;
            let on = std::mem::replace(&mut self.on, true);
            self.run_due(now);
            self.on = on;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_of_packages_counts_once_it_settles() {
        let mut w = PackageWatch { seen: 1, ..Default::default() };
        assert!(!w.settled(1));
        assert!(!w.settled(2));
        assert!(!w.settled(3));
        assert!(w.settled(3));
        assert!(!w.settled(3));
    }
}
