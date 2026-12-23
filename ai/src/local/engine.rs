//! The engine that runs downloaded models: llama.cpp's `llama-server`.
//!
//! llama.cpp publishes one Linux archive per processor with its Vulkan
//! backend and every processor backend in it (29 MB): a card of any maker is
//! used when its Vulkan driver is there, the processor otherwise. The archive
//! needs glibc 2.34, libstdc++, libgomp and OpenSSL 3. Where the system lacks
//! one of them (Alpine has no glibc at all) Lite adds a private copy of those
//! libraries, five packages of Ubuntu 24.04 from Launchpad (6 MB), and starts
//! the program through that copy's own loader. Such a process cannot load the
//! system's graphics drivers, so there it runs on the processor.
//!
//! Every file is pinned here with its SHA-256. The same private libraries
//! carry YuE2's engine ([`crate::music::yue2`]) on such a system.
//!
//! A `llama-server` the user has on `PATH` (or in `LITE_LLAMA_SERVER`) is
//! used when Lite's own is not installed.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The release: llama.cpp v1.2.0, whose archives are those of this build.
pub const BUILD: &str = "b13368";
/// The marker of an engine that needs the private libraries.
pub const NEEDS_RUNTIME: &str = "needs-runtime";

/// A file to fetch: where it is, its SHA-256 and its size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pin {
    pub url: &'static str,
    pub sha256: &'static str,
    pub size: u64,
}

const LLAMA_X64: Pin = Pin {
    url: "https://github.com/ggml-org/llama.cpp/releases/download/b13368/llama-b13368-bin-ubuntu-vulkan-x64.tar.gz",
    sha256: "cf3808175fe69d93f2b5283a9585638603cb61a7b4e6bb7e03fc2f8994ebddd5",
    size: 29_003_767,
};
const LLAMA_ARM64: Pin = Pin {
    url: "https://github.com/ggml-org/llama.cpp/releases/download/b13368/llama-b13368-bin-ubuntu-vulkan-arm64.tar.gz",
    sha256: "fc115b1915440b027e787cbeb323afca71c79f461ac3e264f0df744b0c4f31be",
    size: 24_392_530,
};

macro_rules! deb {
    ($name:literal, $sha:literal, $size:literal) => {
        Pin { url: concat!("https://launchpad.net/ubuntu/+archive/primary/+files/", $name), sha256: $sha, size: $size }
    };
}

/// glibc, libgcc, libgomp, OpenSSL and libstdc++ of Ubuntu 24.04.
const RUNTIME_X64: [Pin; 5] = [
    deb!("libc6_2.39-0ubuntu8.13_amd64.deb", "e6fe66bfd5bbb40043020611458689937464965f928832128bb952deb6c4e37f", 3_265_412),
    deb!("libgcc-s1_14.2.0-4ubuntu2~24.04.2_amd64.deb", "7f73898296df2842701361260233d9938c7d3b4a8bbdf358db315ad7f156f193", 78_378),
    deb!("libgomp1_14.2.0-4ubuntu2~24.04.2_amd64.deb", "cfbb598141bdb90dfb7a76bd15de5c8997d555a77bee979fb3c3081d945c27d4", 147_836),
    deb!("libssl3t64_3.0.13-0ubuntu3.18_amd64.deb", "c2c941886904b537c1ce781eb0f6a4ff212c57daa699a1c721863693422049b9", 1_944_668),
    deb!("libstdc++6_14.2.0-4ubuntu2~24.04.2_amd64.deb", "6bbdae98df0b6ecaa52f552a6c09669f9b36421fa7f1062b364b08eef4caf82d", 792_116),
];
const RUNTIME_ARM64: [Pin; 5] = [
    deb!("libc6_2.39-0ubuntu8.13_arm64.deb", "c8440b6380f1a4a541cab5f7b9beac779f8d60a783aa2f93e54e217da6d6f1b8", 2_779_942),
    deb!("libgcc-s1_14.2.0-4ubuntu2~24.04.2_arm64.deb", "4523d90c86019f5c8c2306694e9406af7e52c77b4ec49712e6a289206bbfd26f", 61_874),
    deb!("libgomp1_14.2.0-4ubuntu2~24.04.2_arm64.deb", "ded4e23c71dee7cd1a582e7ccfb27ee97dcbbb90c7f7670a9bd3e6f090ea26e8", 145_146),
    deb!("libssl3t64_3.0.13-0ubuntu3.18_arm64.deb", "c32cf1b23fd72bce119ddd73f742cbc988fab9cb72d183b6838f53e022eb0e61", 1_838_100),
    deb!("libstdc++6_14.2.0-4ubuntu2~24.04.2_arm64.deb", "6ddb542639adfbdc851585c20e6bf26c3df8ef5d05f250859fff0d2892348d20", 751_100),
];
/// The version in the private libraries' folder name: raised with the pins.
const RUNTIME: &str = "noble-1";

/// llama.cpp's archive for a Rust `target_arch`.
pub fn archive_for(arch: &str) -> Option<Pin> {
    match arch {
        "x86_64" => Some(LLAMA_X64),
        "aarch64" => Some(LLAMA_ARM64),
        _ => None,
    }
}

pub fn runtime_for(arch: &str) -> &'static [Pin] {
    match arch {
        "x86_64" => &RUNTIME_X64,
        "aarch64" => &RUNTIME_ARM64,
        _ => &[],
    }
}

/// This machine's archive; `None` when there is none for its processor.
pub fn archive() -> Option<Pin> {
    archive_for(std::env::consts::ARCH)
}

/// The dynamic loader's file name.
fn loader() -> &'static str {
    if std::env::consts::ARCH == "aarch64" {
        "ld-linux-aarch64.so.1"
    } else {
        "ld-linux-x86-64.so.2"
    }
}

/// Lite's own engine: `LITE_LLAMA_DIR`, else `~/.local/share/lite/llama`.
pub fn root() -> PathBuf {
    std::env::var_os("LITE_LLAMA_DIR").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| crate::paths::data_dir("llama"))
}

/// The unpacked archive in `root`.
pub fn dist(root: &Path) -> PathBuf {
    root.join("dist")
}

/// The private libraries' folder, one for every engine.
pub fn runtime_dir() -> PathBuf {
    std::env::var_os("LITE_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| crate::paths::data_dir("runtime")).join(RUNTIME)
}

/// The private libraries are installed.
pub fn has_runtime(dir: &Path) -> bool {
    dir.join(loader()).is_file()
}

/// This system has no GNU C library: the engine needs the private one, and
/// cannot use the graphics card.
pub fn needs_runtime() -> bool {
    !crate::ollama::has_glibc()
}

/// How to start an unpacked program: `exe`, through the private libraries
/// when its folder says it needs them. It starts in its own folder, where it
/// looks for its backends.
pub fn command(exe: &Path) -> Command {
    let dir = exe.parent().unwrap_or(Path::new("/")).to_path_buf();
    if !dir.join(NEEDS_RUNTIME).exists() {
        let mut c = Command::new(exe);
        // The user's own program starts where the user would start it.
        if dir.starts_with(root()) {
            c.current_dir(&dir);
        }
        return c;
    }
    through(&runtime_dir(), exe, &dir)
}

/// `exe` through the loader and libraries in `runtime`.
pub fn through(runtime: &Path, exe: &Path, dir: &Path) -> Command {
    let mut c = Command::new(runtime.join(loader()));
    c.arg("--library-path").arg(format!("{}:{}", runtime.display(), dir.display())).arg("--argv0").arg(exe).arg(exe).current_dir(dir);
    c
}

/// Whether `cmd` ends well, saying nothing (a program asked for its version).
pub fn runs(mut cmd: Command) -> bool {
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// RADV miscomputes integer dot products on some AMD cards.
pub fn kind_to_amd(cmd: &mut Command) {
    const VAR: &str = "GGML_VK_DISABLE_INTEGER_DOT_PRODUCT";
    if std::env::var_os(VAR).is_none() && lite_hw::machine().gpus.iter().any(|g| g.vendor == lite_hw::Vendor::Amd) {
        cmd.env(VAR, "1");
    }
}

/// The user's own program is new enough: it lets a model go when idle and
/// fits it to the memory by itself. Asked once.
fn suits(exe: &Path) -> bool {
    static SEEN: std::sync::Mutex<Vec<(PathBuf, bool)>> = std::sync::Mutex::new(Vec::new());
    let Ok(mut seen) = SEEN.lock() else { return false };
    if let Some(s) = seen.iter().find(|s| s.0 == exe) {
        return s.1;
    }
    let ok = Command::new(exe).arg("--help").stdin(Stdio::null()).output().is_ok_and(|o| {
        let text = String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
        ["--sleep-idle-seconds", "--fit", "--cache-ram"].iter().all(|f| text.contains(f))
    });
    seen.push((exe.to_path_buf(), ok));
    ok
}

/// The `llama-server` to run.
#[derive(Clone, Debug, PartialEq)]
pub struct Engine {
    pub path: PathBuf,
    /// Lite's own copy.
    pub ours: bool,
    /// It can use the graphics card.
    pub card: bool,
}

/// Lite's own copy when installed, else the user's.
pub fn find() -> Option<Engine> {
    find_in(&root())
}

pub fn find_in(root: &Path) -> Option<Engine> {
    let own = dist(root).join("llama-server");
    if own.is_file() {
        let card = !dist(root).join(NEEDS_RUNTIME).exists();
        return Some(Engine { path: own, ours: true, card });
    }
    let named = std::env::var_os("LITE_LLAMA_SERVER").filter(|v| !v.is_empty()).map(PathBuf::from).filter(|p| p.is_file());
    named.or_else(|| crate::ollama::which("llama-server")).filter(|p| suits(p)).map(|path| Engine { path, ours: false, card: true })
}

/// What a download of the engine takes here, and whether models would run on
/// the card with it.
pub fn plan() -> Option<(Vec<Pin>, bool)> {
    let mut v = vec![archive()?];
    let own = needs_runtime();
    if own && !has_runtime(&runtime_dir()) {
        v.extend(runtime_for(std::env::consts::ARCH));
    }
    Some((v, !own))
}

/// How the private libraries are fetched, for any engine's archive.
pub fn with_runtime(p: super::jobs::Program) -> super::jobs::Program {
    let dir = runtime_dir();
    let beside = dir.parent().unwrap_or(&dir).to_path_buf();
    let runtime = runtime_for(std::env::consts::ARCH).iter().map(|d| want(d, &beside)).collect();
    super::jobs::Program { bare: needs_runtime(), runtime_dir: dir, runtime, ..p }
}

/// `pin`, to a file of its own name in `dir`.
pub fn want(pin: &Pin, dir: &Path) -> super::jobs::Want {
    super::jobs::Want { url: pin.url.into(), sha256: pin.sha256.into(), size: pin.size, to: dir.join(pin.url.rsplit('/').next().unwrap_or("file")) }
}

/// The download of llama.cpp for this machine.
pub fn job() -> Option<super::jobs::Job> {
    use super::jobs::{After, Item, Job, Kind, Program};
    let root = root();
    let p = with_runtime(Program { to: dist(&root), strip: true, exe: "llama-server".into(), probe: "--version".into(), ..Program::default() });
    let item = Item { want: want(&archive()?, &root), after: After::Unpack(Box::new(p)), ..Item::default() };
    Some(Job { id: "llama.cpp".into(), kind: Kind::Engine, title: "llama.cpp".into(), items: vec![item], ..Job::default() })
}

/// Removes Lite's own engine (the private libraries stay when YuE2 uses them).
pub fn remove() -> std::io::Result<()> {
    let d = dist(&root());
    if d.exists() {
        std::fs::remove_dir_all(d)?;
    }
    if !crate::music::yue2::engine_dir().join(NEEDS_RUNTIME).exists() {
        let _ = std::fs::remove_dir_all(runtime_dir());
    }
    Ok(())
}

#[cfg(feature = "net")]
pub mod unpack {
    //! Archives into folders: a `.tar.gz` and Ubuntu's packages.

    use std::fs;
    use std::io::{Read, Seek, SeekFrom};
    use std::path::{Component, Path, PathBuf};

    /// Unpacks what is under `inside` (after the archive's top folder when
    /// `strip`) into `to`, without the files whose name starts as one of
    /// `leave`. A path or a link that leaves the folder is left out.
    pub fn tar(reader: impl Read, to: &Path, strip: bool, inside: &str, leave: &[String], stop: &dyn Fn() -> bool) -> std::io::Result<u32> {
        fs::create_dir_all(to)?;
        let mut a = tar::Archive::new(reader);
        a.set_preserve_permissions(true);
        let mut n = 0;
        for e in a.entries()? {
            if stop() {
                return Err(std::io::Error::other("cancelled"));
            }
            let mut e = e?;
            let path: PathBuf = e.path()?.components().filter(|c| !matches!(c, Component::CurDir)).skip(strip as usize).collect();
            let Ok(rel) = path.strip_prefix(inside) else { continue };
            if rel.as_os_str().is_empty() || rel.components().any(|c| !matches!(c, Component::Normal(_))) {
                continue;
            }
            if rel.file_name().and_then(|n| n.to_str()).is_some_and(|n| leave.iter().any(|l| n.starts_with(l.as_str()))) {
                continue;
            }
            let kind = e.header().entry_type();
            // Only a link to a neighbour (`libggml.so` to `libggml.so.1`).
            if kind.is_symlink() && !e.link_name()?.is_some_and(|l| l.components().count() == 1 && matches!(l.components().next(), Some(Component::Normal(_)))) {
                continue;
            }
            if !(kind.is_file() || kind.is_dir() || kind.is_symlink()) {
                continue;
            }
            let dest = to.join(rel);
            if let Some(d) = dest.parent() {
                fs::create_dir_all(d)?;
            }
            e.unpack(&dest)?;
            n += 1;
        }
        Ok(n)
    }

    /// The shared libraries of a Debian package (its `data.tar.zst`), without
    /// their folders, into `to`. Links become copies of what they name.
    pub fn deb(path: &Path, to: &Path) -> std::io::Result<u32> {
        fs::create_dir_all(to)?;
        let mut f = fs::File::open(path)?;
        let bad = |m: &str| std::io::Error::other(m.to_string());
        let mut magic = [0u8; 8];
        f.read_exact(&mut magic)?;
        if &magic != b"!<arch>\n" {
            return Err(bad("not a package"));
        }
        loop {
            let mut h = [0u8; 60];
            f.read_exact(&mut h).map_err(|_| bad("no data in the package"))?;
            let text = |r: std::ops::Range<usize>| String::from_utf8_lossy(&h[r]).trim().trim_end_matches('/').to_string();
            let size: u64 = text(48..58).parse().map_err(|_| bad("a damaged package"))?;
            if text(0..16) != "data.tar.zst" {
                f.seek(SeekFrom::Current((size + size % 2) as i64))?;
                continue;
            }
            let mut a = tar::Archive::new(zstd::stream::read::Decoder::new(f.take(size))?);
            let (mut n, mut links) = (0, Vec::new());
            for e in a.entries()? {
                let mut e = e?;
                let path = e.path()?.into_owned();
                let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_string) else { continue };
                // Only the libraries themselves: no plugins, no documents.
                let folder = path.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or("");
                if !name.contains(".so") || !folder.ends_with("-linux-gnu") {
                    continue;
                }
                if e.header().entry_type().is_file() {
                    e.unpack(to.join(&name))?;
                    n += 1;
                } else if let Some(l) = e.link_name()?.and_then(|l| l.file_name().map(|n| n.to_os_string())) {
                    links.push((name, l));
                }
            }
            for (name, l) in links {
                let from = to.join(l);
                if from.is_file() {
                    fs::copy(from, to.join(name))?;
                    n += 1;
                }
            }
            return Ok(n);
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    #[test]
    fn every_pin_is_https_and_whole() {
        for arch in ["x86_64", "aarch64"] {
            let pins: Vec<Pin> = archive_for(arch).into_iter().chain(runtime_for(arch).iter().copied()).collect();
            assert_eq!(pins.len(), 6);
            for p in pins {
                assert!(p.url.starts_with("https://") && p.sha256.len() == 64 && p.size > 0, "{}", p.url);
            }
            assert!(archive_for(arch).unwrap().url.contains(BUILD));
        }
        assert!(archive_for("riscv64").is_none() && runtime_for("riscv64").is_empty());
    }

    #[test]
    fn an_engine_that_needs_them_starts_through_the_private_libraries() {
        let c = through(Path::new("/r"), Path::new("/e/llama-server"), Path::new("/e"));
        let args: Vec<_> = c.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(c.get_program(), Path::new("/r").join(loader()));
        assert_eq!(args, ["--library-path", "/r:/e", "--argv0", "/e/llama-server", "/e/llama-server"]);
        assert_eq!(c.get_current_dir(), Some(Path::new("/e")));
    }

    #[test]
    fn lites_own_engine_comes_first() {
        let dir = tempfile::tempdir().unwrap();
        let d = dist(dir.path());
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("llama-server"), "").unwrap();
        let e = find_in(dir.path()).unwrap();
        assert!(e.ours && e.card);
        std::fs::write(d.join(NEEDS_RUNTIME), "").unwrap();
        assert!(!find_in(dir.path()).unwrap().card);
    }

    #[cfg(feature = "net")]
    #[test]
    fn archives_stay_in_their_folder() {
        let mut t = tar::Builder::new(Vec::new());
        let mut add = |path: &str, data: &[u8]| {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o755);
            h.set_cksum();
            t.append_data(&mut h, path, data).unwrap();
        };
        add("llama-b1/llama-server", b"bin");
        add("llama-b1/libllama.so.1", b"lib");
        add("other/readme", b"text");
        for (name, target) in [("llama-b1/libllama.so", "libllama.so.1"), ("llama-b1/evil", "../../../etc/passwd")] {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::Symlink);
            h.set_size(0);
            h.set_cksum();
            t.append_link(&mut h, name, target).unwrap();
        }
        let data = t.into_inner().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let n = unpack::tar(&data[..], &dir.path().join("a"), true, "", &[], &|| false).unwrap();
        assert_eq!(n, 4);
        assert_eq!(std::fs::read(dir.path().join("a/libllama.so")).unwrap(), b"lib");
        assert!(!dir.path().join("a/evil").exists() && std::fs::symlink_metadata(dir.path().join("a/evil")).is_err());
        assert!(unpack::tar(&data[..], &dir.path().join("b"), true, "", &[], &|| true).is_err());
        // Only one folder of an archive.
        assert_eq!(unpack::tar(&data[..], &dir.path().join("c"), false, "other", &[], &|| false).unwrap(), 1);
        assert_eq!(unpack::tar(&data[..], &dir.path().join("d"), false, "other", &["read".into()], &|| false).unwrap(), 0);
    }

    /// A package shaped like Ubuntu's.
    #[cfg(feature = "net")]
    pub fn package(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut t = tar::Builder::new(Vec::new());
        for (p, d) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(d.len() as u64);
            h.set_mode(0o755);
            h.set_cksum();
            t.append_data(&mut h, p, *d).unwrap();
        }
        let data = zstd::stream::encode_all(&t.into_inner().unwrap()[..], 3).unwrap();
        let mut out = b"!<arch>\n".to_vec();
        for (name, d) in [("debian-binary", b"2.0\n1".to_vec()), ("data.tar.zst", data)] {
            out.extend(format!("{name:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n", 0, 0, 0, 100644, d.len()).as_bytes());
            out.extend(&d);
            if d.len() % 2 == 1 {
                out.push(b'\n');
            }
        }
        out
    }

    #[cfg(feature = "net")]
    #[test]
    fn libraries_come_out_of_a_package() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.deb");
        std::fs::write(&p, package(&[("usr/lib/x86_64-linux-gnu/libc.so.6", b"libc"), ("usr/lib/x86_64-linux-gnu/engines-3/afalg.so", b"no"), ("usr/share/doc/libc6/copyright", b"no")])).unwrap();
        assert_eq!(unpack::deb(&p, &dir.path().join("rt")).unwrap(), 1);
        assert_eq!(std::fs::read(dir.path().join("rt/libc.so.6")).unwrap(), b"libc");
        std::fs::write(&p, "no package").unwrap();
        assert!(unpack::deb(&p, &dir.path().join("rt")).is_err());
    }
}
