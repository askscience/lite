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

/// Checks once; the exit status.
pub fn run() -> i32 {
    let mut b = backend::detect();
    let list = match b.updates() {
        Ok(l) => l,
        Err(e) => {
            eprintln!("{APP}: updates: {e}");
            return 1;
        }
    };
    let path = seen_path();
    let print = fingerprint(&list);
    let before = std::fs::read_to_string(&path).unwrap_or_default();
    if list.is_empty() {
        if !before.is_empty() {
            lite_core::bus::send(SERVICE, &format!("withdraw {APP} {KEY}"));
            let _ = std::fs::remove_file(&path);
        }
        return 0;
    }
    if print == before {
        return 0;
    }
    // Remembered only once shown: with no daemon running, the next run tries again.
    if lite_core::bus::send(SERVICE, &format!("notify {}", notification(&list))) {
        let _ = lite_core::paths::write_atomic(&path, print.as_bytes());
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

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
