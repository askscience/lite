//! Lite's own package repository on this system: is it there, and adding it.
//!
//! Adding a repository and its signing key is a change to `/etc`, so it runs
//! as root through `pkexec` (polkit asks the password through the session's
//! agent) with one small helper, `lite-store-repo`, that does only that. The
//! helper looks at what the system has (`/etc/apk`, `/etc/apt`,
//! `/etc/yum.repos.d`, `/etc/zypp`) and writes the matching entry with the
//! key shipped in `share/lite/store/keys/`; no network is used for the key.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The repository's address, as it appears in every format's configuration.
pub const MARK: &str = "askscience.github.io/lite-packages";

/// Whether a repository entry for Lite exists under `root`.
pub fn configured(root: &Path) -> bool {
    let has = |p: &Path| std::fs::read_to_string(p).is_ok_and(|t| t.lines().any(|l| !l.trim_start().starts_with('#') && l.contains(MARK)));
    if has(&root.join("etc/apk/repositories")) || has(&root.join("etc/apt/sources.list")) {
        return true;
    }
    for dir in ["etc/apt/sources.list.d", "etc/yum.repos.d", "etc/zypp/repos.d"] {
        if let Ok(rd) = std::fs::read_dir(root.join(dir)) {
            if rd.flatten().any(|e| has(&e.path())) {
                return true;
            }
        }
    }
    false
}

/// Whether the helper can add the repository on this kind of system.
pub fn supported(root: &Path) -> bool {
    ["etc/apk", "etc/apt", "etc/yum.repos.d", "etc/zypp/repos.d"].iter().any(|d| root.join(d).is_dir())
}

/// The helper next to the running program: `<prefix>/libexec/lite/lite-store-repo`.
pub fn helper() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let prefix = exe.parent()?.parent()?;
    let p = prefix.join("libexec/lite/lite-store-repo");
    p.is_file().then_some(p)
}

/// `pkexec`, when installed.
pub fn pkexec() -> Option<PathBuf> {
    ["/usr/bin/pkexec", "/bin/pkexec", "/usr/local/bin/pkexec"].iter().map(PathBuf::from).find(|p| p.is_file())
}

/// Adds the repository: runs the helper through pkexec and waits. Err holds
/// what to tell the user; `Ok(false)` means the password was refused or the
/// dialog dismissed.
pub fn add() -> Result<bool, String> {
    let helper = helper().ok_or("lite-store-repo is missing")?;
    let pk = pkexec().ok_or("pkexec is missing (polkit)")?;
    let out = Command::new(pk).arg(&helper).output().map_err(|e| e.to_string())?;
    match out.status.code() {
        Some(0) => Ok(true),
        // pkexec: 126 not authorized or dismissed, 127 authorization failed.
        Some(126) | Some(127) => Ok(false),
        _ => Err(String::from_utf8_lossy(&out.stderr).trim().lines().last().unwrap_or("lite-store-repo failed").to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_entry() {
        let root = std::env::temp_dir().join(format!("lite-store-repo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("etc/apt/sources.list.d")).unwrap();
        assert!(supported(&root));
        assert!(!configured(&root));
        std::fs::write(root.join("etc/apt/sources.list.d/lite.list"), "# deb https://askscience.github.io/lite-packages/apt lite main\n").unwrap();
        assert!(!configured(&root), "a comment does not count");
        std::fs::write(root.join("etc/apt/sources.list.d/lite.list"), "deb [signed-by=/usr/share/keyrings/lite-archive.gpg] https://askscience.github.io/lite-packages/apt lite main\n").unwrap();
        assert!(configured(&root));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
