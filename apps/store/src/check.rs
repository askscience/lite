//! `lite-store --check-updates`: run by lite-notifications at login (after a
//! few minutes) and every six hours, never while the machine saves energy
//! (docs/notifications.md). Asks the package service what can be updated
//! (PackageKit `GetUpdates`, apk-polkit-rs `ListUpgradablePackages`: the
//! lists the system already has, nothing is downloaded and no password is
//! asked) and posts "N updates available" with an Update button that opens
//! the Updates tab. The same set of updates is announced once; when there
//! are none any more, the notification is withdrawn.

use lite_store_core::backend::{self, Update};
use lite_ui::i18n;
use serde_json::json;

use crate::APP;

const SERVICE: &str = "lite-notifications";
/// The notification's key: a newer check replaces it.
const KEY: &str = "updates";

/// The file that remembers the set last announced.
fn seen_path() -> std::path::PathBuf {
    lite_store_core::cache_dir().join("announced-updates")
}

/// One line per update, sorted: what is compared between runs.
pub fn fingerprint(list: &[Update]) -> String {
    let mut v: Vec<String> = list.iter().map(|u| format!("{} {}", u.name, u.to)).collect();
    v.sort();
    v.join("\n")
}

/// The notification for `list` (not empty).
pub fn notification(list: &[Update]) -> serde_json::Value {
    let n = list.len() as i64;
    let mut names: Vec<&str> = list.iter().map(|u| u.name.as_str()).collect();
    names.sort_unstable();
    let shown = names.iter().take(3).copied().collect::<Vec<_>>().join(", ");
    let body = if list.len() > 3 { i18n::tp("store.notify.more", n - 3, &[("names", &shown)]) } else { shown };
    json!({
        "app": APP,
        "icon": "ui/download",
        "title": i18n::tp("store.notify.title", n, &[]),
        "body": body,
        "open": "updates",
        "key": KEY,
        "actions": [{ "label": i18n::t("store.notify.update"), "cmd": "updates" }],
    })
}

/// What to tell the daemon, given what was last announced and what is there now.
#[derive(Debug, PartialEq)]
pub enum Say {
    Nothing,
    /// The updates are gone: take the notification away.
    Withdraw,
    /// Fewer than announced: correct the notification, without showing it again.
    Correct,
    /// Something new: show it.
    Announce,
}

/// `announce`: false in the Store's window, where the user already sees the list.
pub fn what_to_say(before: &str, now: &str, announce: bool) -> Say {
    if now == before {
        return Say::Nothing;
    }
    if now.is_empty() {
        return Say::Withdraw;
    }
    let known: std::collections::HashSet<&str> = before.lines().collect();
    if now.lines().all(|l| known.contains(l)) {
        Say::Correct
    } else if announce {
        Say::Announce
    } else if before.is_empty() {
        Say::Nothing
    } else {
        Say::Correct
    }
}

/// Makes the notification agree with `list`.
pub fn reconcile(list: &[Update], announce: bool) {
    let path = seen_path();
    let print = fingerprint(list);
    let before = std::fs::read_to_string(&path).unwrap_or_default();
    // Remembered only once said: with no daemon running, the next run tries again.
    match what_to_say(&before, &print, announce) {
        Say::Nothing => return,
        Say::Withdraw => {
            if lite_core::bus::send(SERVICE, &format!("withdraw {APP} {KEY}")) {
                let _ = std::fs::remove_file(&path);
            }
        }
        Say::Correct => {
            if lite_core::bus::send(SERVICE, &format!("update {}", notification(list))) {
                let _ = lite_core::paths::write_atomic(&path, print.as_bytes());
            }
        }
        Say::Announce => {
            if lite_core::bus::send(SERVICE, &format!("notify {}", notification(list))) {
                let _ = lite_core::paths::write_atomic(&path, print.as_bytes());
            }
        }
    }
}

/// Checks once; the exit status.
pub fn run() -> i32 {
    let mut b = backend::detect();
    match b.updates() {
        Ok(list) => {
            reconcile(&list, true);
            0
        }
        Err(e) => {
            eprintln!("{APP}: updates: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_only_what_changed() {
        assert_eq!(what_to_say("", "a 2", true), Say::Announce);
        assert_eq!(what_to_say("a 2", "a 2", true), Say::Nothing);
        assert_eq!(what_to_say("a 2\nb 3", "b 3", true), Say::Correct);
        assert_eq!(what_to_say("a 2", "a 2\nc 1", true), Say::Announce);
        assert_eq!(what_to_say("a 2", "", false), Say::Withdraw);
        assert_eq!(what_to_say("", "a 2", false), Say::Nothing);
    }

    fn up(n: &str) -> Update {
        Update { name: n.into(), from: "1".into(), to: "2".into(), size: 0 }
    }

    #[test]
    fn counts_and_names_the_updates() {
        lite_ui::i18n::load_str(include_str!("../i18n/en.json"), None);
        let n = notification(&[up("htop"), up("gimp")]);
        assert_eq!(n["title"], "2 updates available");
        assert_eq!(n["body"], "gimp, htop");
        assert_eq!(n["actions"][0]["cmd"], "updates");
        let many: Vec<Update> = ["a", "b", "c", "d", "e"].iter().map(|x| up(x)).collect();
        assert_eq!(notification(&many)["body"], "a, b, c and 2 more");
        assert_eq!(fingerprint(&[up("b"), up("a")]), fingerprint(&[up("a"), up("b")]));
    }
}
