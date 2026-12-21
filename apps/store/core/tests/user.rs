//! The per-user install of Lite's apps from a repository in a folder
//! (`file://`): download, checksum, unpack, desktop entry, update, removal.

use std::io::Write;
use std::path::{Path, PathBuf};

use lite_store_core::backend::{user::User, Backend};
use sha2::{Digest, Sha256};

fn apk(files: &[(&str, &[u8])]) -> Vec<u8> {
    // An .apk is gzip streams of tar parts; control and data in two streams.
    let mut out = Vec::new();
    for part in [&[(".PKGINFO", b"pkgname = lite-notes\n" as &[u8])][..], files] {
        let mut b = tar::Builder::new(Vec::new());
        for (name, data) in part {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o755);
            // Raw name bytes: the builder refuses `..`, a hostile package would not.
            h.as_gnu_mut().unwrap().name[..name.len()].copy_from_slice(name.as_bytes());
            h.set_cksum();
            b.append(&h, *data).unwrap();
        }
        let tar = b.into_inner().unwrap();
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&tar).unwrap();
        out.extend(gz.finish().unwrap());
    }
    out
}

fn publish(repo: &Path, versions: &[(&str, &[u8])]) {
    let dir = repo.join("apk").join(std::env::consts::ARCH);
    std::fs::create_dir_all(&dir).unwrap();
    let mut sums = String::new();
    for (file, bytes) in versions {
        std::fs::write(dir.join(file), bytes).unwrap();
        sums.push_str(&format!("{:x}  {file}\n", Sha256::digest(bytes)));
    }
    sums.push_str(&format!("{}  lite-bad-1.0.0-r1.apk\n", "0".repeat(64)));
    std::fs::write(dir.join("lite-bad-1.0.0-r1.apk"), apk(&[("usr/bin/lite-bad", b"x")])).unwrap();
    std::fs::write(repo.join("SHA256SUMS"), sums).unwrap();
}

#[test]
fn installs_updates_and_removes() {
    let base: PathBuf = std::env::temp_dir().join(format!("lite-store-user-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (repo, data, cache) = (base.join("repo"), base.join("data"), base.join("cache"));
    let home = data.join("lite/apps");
    let v1 = apk(&[("usr/bin/lite-notes", b"#!/bin/sh\necho 1\n"), ("usr/share/applications/lite-notes.desktop", b"[Desktop Entry]\nName=Notes\nExec=lite-notes %F\n"), ("usr/../etc/evil", b"no")]);
    publish(&repo, &[("lite-notes-0.1.2-r1.apk", &v1)]);
    let url = format!("file://{}", repo.display());
    let mut b = User::with(home.clone(), data.clone(), cache.clone(), url.clone());
    assert!(!b.system_wide());

    let e = b.install(&["gimp".into()], &mut |_| true).unwrap_err();
    assert!(e.message.contains("only Lite"), "{e:?}");
    let e = b.install(&["lite-bad".into()], &mut |_| true).unwrap_err();
    assert!(e.message.contains("checksum"), "{e:?}");

    b.install(&["lite-notes".into()], &mut |_| true).unwrap();
    let bin = home.join("bin/lite-notes");
    assert!(bin.is_file());
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&bin).unwrap().permissions().mode() & 0o111, 0o111);
    let desktop = std::fs::read_to_string(data.join("applications/lite-notes.desktop")).unwrap();
    assert!(desktop.contains(&format!("Exec={}/bin/lite-notes %F", home.display())), "{desktop}");
    assert!(!base.join("etc/evil").exists() && !data.join("etc/evil").exists());
    assert_eq!(b.installed().unwrap().get("lite-notes").map(String::as_str), Some("0.1.2-r1"));
    assert!(b.updates().unwrap().is_empty());

    // A newer version appears in the repository.
    let v2 = apk(&[("usr/bin/lite-notes", b"#!/bin/sh\necho 2\n")]);
    publish(&repo, &[("lite-notes-0.1.2-r1.apk", &v1), ("lite-notes-0.1.3-r1.apk", &v2)]);
    b.refresh(&mut |_| true).unwrap();
    let up = b.updates().unwrap();
    assert_eq!(up.len(), 1);
    assert_eq!(up[0].to, "0.1.3-r1");
    b.update(&[], &mut |_| true).unwrap();
    assert_eq!(std::fs::read_to_string(&bin).unwrap(), "#!/bin/sh\necho 2\n");
    // The old version's desktop entry went with it.
    assert!(!data.join("applications/lite-notes.desktop").exists());

    b.remove(&["lite-notes".into()], &mut |_| true).unwrap();
    assert!(!bin.exists());
    assert!(b.installed().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&base);
}
