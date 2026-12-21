//! lite-store-repo (apps/store/data/libexec) against fake roots: the entry it
//! writes for each package manager is the one `repo::configured` finds, and a
//! second run changes nothing.

use std::path::{Path, PathBuf};
use std::process::Command;

fn data() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../data")
}

/// A prefix laid out as the package installs it: libexec/lite and share/lite/store/keys.
fn prefix(dir: &Path) -> PathBuf {
    let lib = dir.join("prefix/libexec/lite");
    let keys = dir.join("prefix/share/lite/store/keys");
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::create_dir_all(&keys).unwrap();
    std::fs::copy(data().join("libexec/lite-store-repo"), lib.join("lite-store-repo")).unwrap();
    for k in ["lite-archive.gpg", "lite-archive.asc", "lite-packages.rsa.pub"] {
        std::fs::copy(data().join("keys").join(k), keys.join(k)).unwrap();
    }
    lib.join("lite-store-repo")
}

fn run(helper: &Path, root: &Path) -> std::process::Output {
    Command::new("sh").arg(helper).env("LITE_STORE_REPO_ROOT", root).output().unwrap()
}

#[test]
fn adds_the_repository_everywhere() {
    if unsafe { libc::geteuid() } == 0 {
        return; // the test root is ignored as root
    }
    let dir = std::env::temp_dir().join(format!("lite-store-repo-helper-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let helper = prefix(&dir);
    for (kind, made, key) in [
        ("apk", "etc/apk/repositories", "etc/apk/keys/lite-packages.rsa.pub"),
        ("apt", "etc/apt/sources.list.d/lite.list", "usr/share/keyrings/lite-archive.gpg"),
        ("yum.repos.d", "etc/yum.repos.d/lite.repo", "etc/pki/rpm-gpg/RPM-GPG-KEY-lite"),
        ("zypp/repos.d", "etc/zypp/repos.d/lite.repo", "etc/pki/rpm-gpg/RPM-GPG-KEY-lite"),
    ] {
        let root = dir.join(kind.replace('/', "-"));
        std::fs::create_dir_all(root.join("etc").join(kind)).unwrap();
        assert!(lite_store_core::repo::supported(&root), "{kind}");
        assert!(!lite_store_core::repo::configured(&root), "{kind}");
        let out = run(&helper, &root);
        assert!(out.status.success(), "{kind}: {}", String::from_utf8_lossy(&out.stderr));
        assert!(lite_store_core::repo::configured(&root), "{kind}");
        assert!(root.join(key).is_file(), "{kind}: {key}");
        let first = std::fs::read_to_string(root.join(made)).unwrap();
        assert!(run(&helper, &root).status.success());
        assert_eq!(first, std::fs::read_to_string(root.join(made)).unwrap(), "{kind}: a second run adds nothing");
    }
    let bare = dir.join("bare");
    std::fs::create_dir_all(bare.join("etc")).unwrap();
    assert_eq!(run(&helper, &bare).status.code(), Some(3));
    std::fs::remove_dir_all(&dir).unwrap();
}
