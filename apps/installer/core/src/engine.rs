//! Writing the system to disk (LiteAura's engine, for a Debian live image).
//!
//! Every command is an argument list, never a shell, and goes through
//! [`System`]: the helper passes [`RealSystem`], the tests one that only records
//! them. Files of the new system are written under [`Paths::target`].
//!
//! The source is the live medium's squashfs. What the live image has to hold is
//! in the app's README.

use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::plan::*;

/// The stages of an install and the percentage each starts at.
/// `driver` only when NVIDIA's is asked for.
pub const STAGES: [(&str, u8); 8] = [("prepare", 3), ("partition", 10), ("format", 22), ("unpack", 35), ("configure", 72), ("driver", 78), ("bootloader", 88), ("finish", 96)];

/// Packages of the live session that the installed system must not keep.
const LIVE_PACKAGES: &[&str] = &["live-boot", "live-boot-initramfs-tools", "live-boot-doc", "live-config", "live-config-systemd", "live-tools", "lite-installer"];
/// The account's groups besides `sudo` (the only one it cannot do without).
/// Not `input`: whoever is in it can read every key typed, passwords too, and logind gives sway its devices.
const GROUPS: &[&str] = &["video", "audio", "netdev", "bluetooth", "lpadmin", "scanner"];
/// What the live image adds for its own session (iso/overlay): the rule that lets its
/// user install without a password, how it signs in, live-config's answers.
const LIVE_FILES: &[&str] = &["etc/polkit-1/rules.d/49-lite-live.rules", "usr/local/lib/lite-live/session", "usr/local/lib/lite-live", "etc/live/config.conf", "etc/live"];
/// What the live image adds for Macs with the T2 chip (iso/t2.list, iso/overlay), off again
/// on any other computer.
const T2_PACKAGES: &[&str] = &["linux-t2-lts", "apple-firmware-script", "tiny-dfr", "t2fanrd", "apple-t2-audio-config", "lite-t2", "lite-touchbar", "t2-touchid", "t2-ncm"];
const T2_FILES: &[&str] = &[
    "etc/apt/sources.list.d/t2.list",
    "usr/share/keyrings/t2-ubuntu-repo.gpg",
    "usr/share/initramfs-tools/modules.d/lite-t2",
    "etc/systemd/system/multi-user.target.wants/lite-t2-firmware.service",
    "etc/systemd/system/lite-t2-firmware.service",
    "usr/local/lib/lite-t2/firmware",
    "usr/local/lib/lite-t2",
];
const NVIDIA_SOURCES: &str = "etc/apt/sources.list.d/nvidia.list";
const NVIDIA_OPTIONS: &str = "etc/modprobe.d/lite-nvidia.conf";
/// Before the real one in the path of the packages' own scripts.
const SYSTEMCTL: (&str, &str) = ("usr/local/sbin/systemctl", include_str!("systemctl-in-chroot"));
const LIVE_FIRMWARE: &str = "lib/firmware/brcm";

pub trait System {
    /// Runs a program and returns what it printed, or why it failed.
    fn run(&mut self, program: &str, args: &[&str], stdin: Option<&str>) -> Result<String, String>;
}

pub struct RealSystem;

impl System for RealSystem {
    fn run(&mut self, program: &str, args: &[&str], stdin: Option<&str>) -> Result<String, String> {
        let fail = |e: std::io::Error| format!("cannot run {program}: {e}");
        let mut child = Command::new(program)
            .args(args)
            .env("PATH", "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin")
            .env("LC_ALL", "C")
            .env("DEBIAN_FRONTEND", "noninteractive")
            .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(fail)?;
        if let (Some(mut pipe), Some(text)) = (child.stdin.take(), stdin) {
            pipe.write_all(text.as_bytes()).map_err(fail)?;
        }
        let out = child.wait_with_output().map_err(fail)?;
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if out.status.success() {
            return Ok(stdout);
        }
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(format!("{program} {args:?} failed ({}): {}", out.status, if stderr.is_empty() { stdout } else { stderr }))
    }
}

pub struct Paths {
    pub target: PathBuf,
    pub source: PathBuf,
    pub medium: PathBuf,
    /// The live session's root, where the Wi-Fi firmware of a Mac is.
    pub root: PathBuf,
}

impl Default for Paths {
    fn default() -> Self {
        Paths { target: "/run/lite-installer/target".into(), source: "/run/lite-installer/source".into(), medium: "/run/live/medium/live".into(), root: "/".into() }
    }
}

struct Part {
    role: Role,
    path: String,
}

/// What to undo however the install ends: mounts and swap, newest first.
struct Cleanup<'a> {
    system: &'a mut dyn System,
    mounts: Vec<String>,
    swaps: Vec<String>,
}

impl Cleanup<'_> {
    fn mount(&mut self, args: &[&str], at: &Path) -> Result<(), String> {
        fs::create_dir_all(at).map_err(|e| format!("mkdir {}: {e}", at.display()))?;
        let at = at.to_string_lossy().into_owned();
        let mut all = args.to_vec();
        all.push(&at);
        self.system.run("mount", &all, None)?;
        self.mounts.push(at);
        Ok(())
    }
}

impl Drop for Cleanup<'_> {
    fn drop(&mut self) {
        for swap in self.swaps.drain(..).rev() {
            let _ = self.system.run("swapoff", &[&swap], None);
        }
        for at in self.mounts.drain(..).rev() {
            if self.system.run("umount", &[&at], None).is_err() {
                let _ = self.system.run("umount", &["-l", &at], None);
            }
        }
    }
}

/// Installs `plan`, which the caller has checked against a fresh probe.
/// Cancelling is honoured between stages; once partitioning starts the disk is
/// changed either way.
pub fn apply(plan: &InstallPlan, system: &mut dyn System, paths: &Paths, cancel: &AtomicBool, progress: &mut dyn FnMut(&str, u8)) -> Result<Option<String>, String> {
    let mut stage = |name: &str| {
        if cancel.load(Ordering::SeqCst) {
            return Err("cancelled".to_string());
        }
        progress(name, STAGES.iter().find(|s| s.0 == name).map_or(0, |s| s.1));
        Ok(())
    };
    let mut cleanup = Cleanup { system, mounts: Vec::new(), swaps: Vec::new() };
    let disk = plan.target.path.as_str();

    stage("prepare")?;
    let squashfs = paths.medium.join("filesystem.squashfs");
    cleanup.mount(&["-o", "loop,ro", &squashfs.to_string_lossy()], &paths.source)?;

    stage("partition")?;
    let parts = make_partitions(plan, cleanup.system)?;
    cleanup.system.run("partprobe", &[disk], None)?;
    let _ = cleanup.system.run("udevadm", &["settle"], None);

    stage("format")?;
    for part in &parts {
        match part.role {
            // A reused startup partition is never formatted.
            Role::Esp if plan.mode != Mode::Existing => cleanup.system.run("mkfs.vfat", &["-F32", "-n", "LITEESP", &part.path], None)?,
            Role::Esp => String::new(),
            Role::Swap => cleanup.system.run("mkswap", &["-L", "LITESWAP", &part.path], None)?,
            Role::Root => cleanup.system.run("mkfs.ext4", &["-F", "-L", "LITEROOT", &part.path], None)?,
            Role::Home => cleanup.system.run("mkfs.ext4", &["-F", "-L", "LITEHOME", &part.path], None)?,
        };
    }
    let find = |role| parts.iter().find(|p| p.role == role);
    let root = find(Role::Root).ok_or("no system partition planned")?;
    let esp = find(Role::Esp).ok_or("no startup partition planned")?;
    let target = paths.target.clone();
    cleanup.mount(&["-t", "ext4", &root.path], &target)?;
    cleanup.mount(&["-t", "vfat", &esp.path], &target.join("boot/efi"))?;
    if let Some(home) = find(Role::Home) {
        cleanup.mount(&["-t", "ext4", &home.path], &target.join("home"))?;
    }
    if let Some(swap) = find(Role::Swap) {
        cleanup.system.run("swapon", &[&swap.path], None)?;
        cleanup.swaps.push(swap.path.clone());
    }

    stage("unpack")?;
    let (from, to) = (format!("{}/", paths.source.display()), format!("{}/", target.display()));
    let mut rsync = vec!["-aHAX", "--numeric-ids", "--one-file-system"];
    let excluded = ["proc", "sys", "dev", "run", "tmp", "var/tmp", "mnt", "media"].map(|d| format!("--exclude=/{d}/*"));
    rsync.extend(excluded.iter().map(String::as_str));
    rsync.extend([from.as_str(), to.as_str()]);
    cleanup.system.run("rsync", &rsync, None)?;

    stage("configure")?;
    for (dir, mode) in [("proc", 0o555), ("sys", 0o555), ("dev", 0o755), ("run", 0o755), ("tmp", 0o1777), ("var/tmp", 0o1777), ("home", 0o755)] {
        let path = target.join(dir);
        fs::create_dir_all(&path).map_err(|e| format!("create {}: {e}", path.display()))?;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(mode));
    }
    let home = find(Role::Home);
    let swap = find(Role::Swap);
    write_fstab(cleanup.system, &target, &root.path, &esp.path, home, swap)?;
    cleanup.mount(&["-t", "proc", "proc"], &target.join("proc"))?;
    cleanup.mount(&["-t", "sysfs", "sysfs"], &target.join("sys"))?;
    cleanup.mount(&["--bind", "/dev"], &target.join("dev"))?;
    cleanup.mount(&["--bind", "/dev/pts"], &target.join("dev/pts"))?;
    cleanup.mount(&["-t", "tmpfs", "tmpfs"], &target.join("run"))?;
    // Only for the boot entry; a machine without it still boots the fallback path.
    let _ = cleanup.mount(&["-t", "efivarfs", "efivarfs"], &target.join("sys/firmware/efi/efivars"));
    configure(plan, cleanup.system, paths)?;

    // Without it the computer still works, on the open driver: no reason to stop.
    let mut warning = None;
    if plan.nvidia {
        stage("driver")?;
        warning = nvidia(cleanup.system, paths).err();
    }

    stage("bootloader")?;
    bootloader(plan, cleanup.system, &target)?;

    stage("finish")?;
    cleanup.system.run("sync", &[], None)?;
    drop(cleanup);
    Ok(warning)
}

/// NVIDIA's driver from Debian, over the live session's network. When anything fails
/// what was put in is taken out again.
fn nvidia(system: &mut dyn System, paths: &Paths) -> Result<(), String> {
    let target = paths.target.as_path();
    let root = target.to_string_lossy().into_owned();
    let mut chroot = |args: &[&str]| {
        let mut all = vec![root.as_str()];
        all.extend_from_slice(args);
        system.run("chroot", &all, None)
    };
    let (resolv, kept) = (target.join("etc/resolv.conf"), target.join("etc/resolv.conf.lite"));
    let had = fs::rename(&resolv, &kept).is_ok();
    // The names of the live session's network, and no service started meanwhile.
    let names = fs::read_to_string(paths.root.join("etc/resolv.conf")).unwrap_or_default();
    let release = fs::read_to_string(target.join("etc/os-release")).unwrap_or_default();
    let suite = release.lines().find_map(|l| l.strip_prefix("VERSION_CODENAME=")).unwrap_or("trixie").trim_matches('"');
    let mut work = || -> Result<(), String> {
        write(target, "etc/resolv.conf", &names)?;
        write(target, "usr/sbin/policy-rc.d", "#!/bin/sh\nexit 101\n")?;
        let _ = fs::set_permissions(target.join("usr/sbin/policy-rc.d"), fs::Permissions::from_mode(0o755));
        write(target, NVIDIA_SOURCES, &format!("deb http://deb.debian.org/debian {suite} contrib non-free\ndeb http://deb.debian.org/debian {suite}-updates contrib non-free\n"))?;
        chroot(&["apt-get", "-q", "-o", "Acquire::Retries=3", "update"])?;
        chroot(&["apt-get", "-q", "-y", "install", "--no-install-recommends", "nvidia-detect"])?;
        // A card older or newer than this driver would be left without a picture.
        let advice = chroot(&["nvidia-detect"])?;
        if !advice.lines().any(|l| l.trim() == "nvidia-driver") {
            return Err(format!("Debian's driver does not cover this card: {}", advice.lines().last().unwrap_or("").trim()));
        }
        // The kernel with its headers: newer ones may be out since the image was made.
        write(target, NVIDIA_OPTIONS, "options nvidia-drm modeset=1 fbdev=1\n")?;
        chroot(&["apt-get", "-q", "-y", "install", "linux-image-amd64", "linux-headers-amd64", "nvidia-driver", "nvidia-smi", "libcuda1"])?;
        let built = chroot(&["dkms", "status"])?;
        if !built.lines().any(|l| l.contains("nvidia") && l.contains("installed")) {
            return Err(format!("the driver was not built for this kernel: {built}"));
        }
        chroot(&["update-initramfs", "-u", "-k", "all"]).map(drop)
    };
    let done = work();
    if done.is_err() {
        let _ = chroot(&["apt-get", "-q", "-y", "purge", "nvidia-driver", "nvidia-kernel-dkms", "nvidia-kernel-common", "nvidia-alternative", "nvidia-detect"]);
        let _ = fs::remove_file(target.join(NVIDIA_OPTIONS));
        let _ = fs::remove_file(target.join(NVIDIA_SOURCES));
        let _ = chroot(&["update-initramfs", "-u", "-k", "all"]);
    }
    let _ = chroot(&["apt-get", "clean"]);
    let _ = fs::remove_file(target.join("usr/sbin/policy-rc.d"));
    let _ = fs::remove_file(&resolv);
    if had {
        let _ = fs::rename(&kept, &resolv);
    }
    done
}

/// What the first sign-in finds, where lite-ai and lite-voice read it.
fn assistant_files(ai: First) -> Vec<(&'static str, String)> {
    if ai.assistant == Assistant::Off {
        return vec![("ai.json", "{\"enabled\":false}\n".into()), ("voice.json", "{\"stt\":\"off\",\"tts\":\"off\"}\n".into())];
    }
    let text = serde_json::to_string(&ai).unwrap_or_default();
    if ai.waits() { vec![(lite_ai::first::FILE, text)] } else { Vec::new() }
}

/// Partition numbers on a disk now.
fn numbers(system: &mut dyn System, disk: &str) -> Result<BTreeSet<u32>, String> {
    let text = system.run("parted", &["-m", "-s", disk, "unit", "MiB", "print"], None)?;
    Ok(text.lines().filter_map(|l| l.split(':').next()?.trim().parse().ok()).collect())
}

pub fn part_path(disk: &str, number: u32) -> String {
    let p = if disk.ends_with(|c: char| c.is_ascii_digit()) { "p" } else { "" };
    format!("{disk}{p}{number}")
}

/// Makes the new partitions, or names the existing ones.
fn make_partitions(plan: &InstallPlan, system: &mut dyn System) -> Result<Vec<Part>, String> {
    let disk = plan.target.path.as_str();
    if plan.mode == Mode::Existing {
        let root = plan.target_partition.as_ref().ok_or("system partition missing")?;
        let esp = plan.esp_partition.as_ref().ok_or("startup partition missing")?;
        return Ok(vec![Part { role: Role::Root, path: root.path.clone() }, Part { role: Role::Esp, path: esp.path.clone() }]);
    }
    let (mut cursor, end) = match plan.mode {
        Mode::Manual => {
            let e = plan.free_extent.ok_or("the chosen free space is missing")?;
            (e.start_bytes.div_ceil(MIB).max(1), Some((e.start_bytes + e.size_bytes) / MIB))
        }
        _ => (1, None),
    };
    let planned: u64 = plan.partitions.iter().map(|p| p.size_bytes.div_ceil(MIB)).sum();
    if end.is_some_and(|end| cursor + planned > end) {
        return Err("the planned partitions do not fit in the chosen free space".into());
    }
    if plan.mode == Mode::Erase {
        system.run("wipefs", &["-a", disk], None)?;
        system.run("parted", &["-s", disk, "mklabel", "gpt"], None)?;
    }
    let mut parts = Vec::new();
    let last = plan.partitions.len().saturating_sub(1);
    for (i, spec) in plan.partitions.iter().enumerate() {
        let before = numbers(system, disk)?;
        let start = cursor.to_string();
        cursor += spec.size_bytes.div_ceil(MIB);
        // The last one of a whole disk takes all that is left.
        let stop = if plan.mode == Mode::Erase && i == last { "100%".to_string() } else { cursor.to_string() };
        let fs = match spec.role {
            Role::Esp => "fat32",
            Role::Swap => "linux-swap",
            _ => "ext4",
        };
        system.run("parted", &["-s", disk, "unit", "MiB", "mkpart", spec.role.name(), fs, &start, &stop], None)?;
        // parted takes the lowest free number, which need not be the highest
        // one plus one: ask which appeared.
        let number = numbers(system, disk)?.difference(&before).next().copied().ok_or("the new partition did not appear")?;
        if spec.role == Role::Esp {
            system.run("parted", &["-s", disk, "set", &number.to_string(), "esp", "on"], None)?;
        }
        parts.push(Part { role: spec.role, path: part_path(disk, number) });
    }
    Ok(parts)
}

fn write(target: &Path, relative: &str, text: &str) -> Result<(), String> {
    let path = target.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
    }
    // Never through a link the image holds (it could point outside the target).
    if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
        let _ = fs::remove_file(&path);
    }
    fs::write(&path, text).map_err(|e| format!("write {}: {e}", path.display()))
}

fn write_fstab(system: &mut dyn System, target: &Path, root: &str, esp: &str, home: Option<&Part>, swap: Option<&Part>) -> Result<(), String> {
    let mut uuid = |path: &str| {
        let out = system.run("blkid", &["-s", "UUID", "-o", "value", path], None)?;
        if out.is_empty() { Err(format!("no UUID for {path}")) } else { Ok(out) }
    };
    let mut fstab = format!("UUID={} / ext4 defaults 0 1\nUUID={} /boot/efi vfat umask=0077 0 1\n", uuid(root)?, uuid(esp)?);
    if let Some(home) = home {
        fstab.push_str(&format!("UUID={} /home ext4 defaults 0 2\n", uuid(&home.path)?));
    }
    if let Some(swap) = swap {
        fstab.push_str(&format!("UUID={} none swap sw 0 0\n", uuid(&swap.path)?));
    }
    write(target, "etc/fstab", &fstab)
}

/// Kernel versions under `lib/modules`, of one flavour.
fn kernels(target: &Path, t2: bool) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(target.join("lib/modules"))
        .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.contains("t2") == t2).collect())
        .unwrap_or_default();
    v.sort_by_key(|n| n.split(|c: char| !c.is_ascii_digit()).filter_map(|x| x.parse::<u32>().ok()).collect::<Vec<_>>());
    v
}

/// The installed packages to remove: the live session's and the other kernel flavour.
fn unwanted(installed: &str, t2: bool) -> Vec<String> {
    installed
        .lines()
        .filter(|p| {
            let kernel = p.starts_with("linux-image-") || p.starts_with("linux-headers-");
            let t2_package = T2_PACKAGES.contains(p) || (kernel && p.contains("-t2"));
            LIVE_PACKAGES.contains(p) || if t2 { kernel && !p.contains("-t2") } else { t2_package }
        })
        .map(str::to_string)
        .collect()
}

pub fn is_apple_wireless_firmware(name: &str) -> bool {
    (name.starts_with("brcm") && name.contains("apple")) || name == "brcmfmac4364b2-pcie.txt" || name == "brcmfmac4364b2-pcie.txcap_blob"
}

fn configure(plan: &InstallPlan, system: &mut dyn System, paths: &Paths) -> Result<(), String> {
    let target = paths.target.as_path();
    let root = target.to_string_lossy().into_owned();
    let chroot = |system: &mut dyn System, args: &[&str], stdin: Option<&str>| {
        let mut all = vec![root.as_str()];
        all.extend_from_slice(args);
        system.run("chroot", &all, stdin)
    };

    write(target, "etc/hostname", &format!("{}\n", plan.hostname))?;
    write(target, "etc/hosts", &format!("127.0.0.1 localhost\n127.0.1.1 {}\n::1 localhost ip6-localhost ip6-loopback\n", plan.hostname))?;

    chroot(system, &["useradd", "-m", "-s", "/bin/bash", "-c", &plan.full_name, &plan.username], None)?;
    chroot(system, &["usermod", "-aG", "sudo", &plan.username], None)?;
    for group in GROUPS {
        // One at a time: usermod refuses the whole list when one is missing.
        let _ = chroot(system, &["usermod", "-aG", group, &plan.username], None);
    }
    chroot(system, &["chpasswd"], Some(&format!("{}:{}\n", plan.username, plan.password)))?;

    let files = assistant_files(plan.ai);
    for (name, text) in &files {
        let file = format!("home/{}/.config/lite/{name}", plan.username);
        write(target, &file, text)?;
        let _ = fs::set_permissions(target.join(&file), fs::Permissions::from_mode(0o600));
    }
    if !files.is_empty() {
        let owner = format!("{0}:{0}", plan.username);
        chroot(system, &["chown", "-R", &owner, &format!("/home/{}/.config", plan.username)], None)?;
    }

    write(target, "etc/default/locale", &format!("LANG={}\n", plan.locale))?;
    write(target, "etc/locale.conf", &format!("LANG={}\n", plan.locale))?;
    let mut gen = fs::read_to_string(target.join("etc/locale.gen")).unwrap_or_default();
    let line = format!("{} UTF-8", plan.locale);
    if !gen.lines().any(|l| l.trim() == line) {
        gen.push_str(&format!("\n{line}\n"));
        write(target, "etc/locale.gen", &gen)?;
    }
    chroot(system, &["locale-gen"], None)?;
    write(target, "etc/default/keyboard", &format!("XKBMODEL=\"pc105\"\nXKBLAYOUT=\"{}\"\nXKBVARIANT=\"\"\nXKBOPTIONS=\"\"\nBACKSPACE=\"guess\"\n", plan.keyboard))?;
    write(target, "etc/timezone", &format!("{}\n", plan.timezone))?;
    let localtime = target.join("etc/localtime");
    let _ = fs::remove_file(&localtime);
    std::os::unix::fs::symlink(Path::new("/usr/share/zoneinfo").join(&plan.timezone), &localtime).map_err(|e| format!("localtime: {e}"))?;

    // Lite's login screen (docs/session.md), in place of the live session's autologin.
    write(target, "etc/greetd/config.toml", "[terminal]\nvt = 7\n\n[default_session]\ncommand = \"lite-greeter\"\nuser = \"_greetd\"\n")?;
    chroot(system, &["systemctl", "enable", "--force", "greetd.service"], None)?;
    chroot(system, &["systemctl", "set-default", "graphical.target"], None)?;
    let t2 = plan.is_t2();
    for file in LIVE_FILES.iter().chain(if t2 { &[] } else { T2_FILES }) {
        let path = target.join(file);
        // A folder only once it is empty.
        let _ = if path.is_dir() { fs::remove_dir(&path) } else { fs::remove_file(&path) };
    }

    // Keep both flavours rather than none when the image lacks the chosen one.
    let version = kernels(target, t2).pop();
    let installed = chroot(system, &["dpkg-query", "-W", "-f", "${Package}\\n"], None)?;
    let purge: Vec<String> = unwanted(&installed, t2).into_iter().filter(|p| version.is_some() || LIVE_PACKAGES.contains(&p.as_str())).collect();
    let version = version.ok_or("the live image has no kernel for this computer")?;
    if !purge.is_empty() {
        let mut args = vec!["dpkg", "--purge"];
        args.extend(purge.iter().map(String::as_str));
        write(target, SYSTEMCTL.0, SYSTEMCTL.1)?;
        let done = fs::set_permissions(target.join(SYSTEMCTL.0), fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string()).and_then(|()| chroot(system, &args, None));
        let _ = fs::remove_file(target.join(SYSTEMCTL.0));
        done?;
    }
    if purge.iter().any(|p| T2_PACKAGES.contains(&p.as_str())) {
        // What only they needed: the compiler that made their driver. Nothing breaks if it stays.
        let _ = chroot(system, &["apt-get", "autoremove", "--purge", "-y"], None);
    }

    // Identity of the live image: the installed system makes its own.
    write(target, "etc/machine-id", "")?;
    let _ = fs::remove_file(target.join("var/lib/dbus/machine-id"));
    if let Ok(entries) = fs::read_dir(target.join("etc/ssh")) {
        let keys: Vec<_> = entries.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("ssh_host_")).collect();
        for key in &keys {
            let _ = fs::remove_file(key.path());
        }
        if !keys.is_empty() {
            chroot(system, &["ssh-keygen", "-A"], None)?;
        }
    }

    if t2 {
        // Read from this Mac's macOS by the live session: it is not in the
        // squashfs, and erasing macOS must not take Wi-Fi with it.
        for entry in fs::read_dir(paths.root.join(LIVE_FIRMWARE)).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let to = target.join(LIVE_FIRMWARE).join(&name);
            if is_apple_wireless_firmware(&name.to_string_lossy()) && !to.exists() {
                let _ = fs::create_dir_all(target.join(LIVE_FIRMWARE)).and_then(|()| fs::copy(entry.path(), to).map(|_| ()));
            }
        }
    }

    let image = target.join(format!("boot/vmlinuz-{version}"));
    if !image.exists() {
        let from = paths.medium.join(if t2 { "vmlinuz-t2" } else { "vmlinuz" });
        fs::create_dir_all(target.join("boot")).map_err(|e| format!("mkdir boot: {e}"))?;
        fs::copy(&from, &image).map_err(|e| format!("kernel image {}: {e}", from.display()))?;
    }
    if t2 && target.join("usr/lib/lite/t2/setup").exists() {
        // Which graphics chip drives the screen is decided in the first files. Lite starts without it too.
        let _ = chroot(system, &["/usr/lib/lite/t2/setup", "--install"], None);
    }
    // After live-boot is gone: its hook would look for a squashfs.
    chroot(system, &["mkinitramfs", "-o", &format!("/boot/initrd.img-{version}"), &version], None)?;
    Ok(())
}

/// GRUB as Debian installs it, so kernel updates rewrite the menu by themselves.
fn bootloader(plan: &InstallPlan, system: &mut dyn System, target: &Path) -> Result<(), String> {
    // A theme or a splash that is not there is passed over by both (lite-boot, docs/boot.md).
    write(target, "etc/default/grub.d/lite.cfg", concat!(
        "GRUB_DISTRIBUTOR=\"Lite\"\n",
        "GRUB_DISABLE_OS_PROBER=false\n",
        "GRUB_CMDLINE_LINUX_DEFAULT=\"quiet splash\"\n",
        "GRUB_THEME=/boot/grub/themes/lite/theme.txt\n",
        "GRUB_GFXMODE=1920x1080,1920x1200,1680x1050,1440x900,1280x800,auto\n",
        "GRUB_GFXPAYLOAD_LINUX=keep\n",
    ))?;
    let root = target.to_string_lossy().into_owned();
    let mut install = |extra: &[&str]| {
        let mut args = vec![root.as_str(), "grub-install", "--target=x86_64-efi", "--efi-directory=/boot/efi"];
        args.extend_from_slice(extra);
        system.run("chroot", &args, None).map(drop)
    };
    // The fallback path every firmware tries. On a reused startup partition one
    // that is already there belongs to another system; a T2 Mac starts nothing
    // else, so it is written there all the same.
    let taken = plan.mode == Mode::Existing && target.join("boot/efi/EFI/BOOT/BOOTX64.EFI").exists();
    if plan.is_t2() {
        install(&["--removable", "--no-nvram"])?;
    } else {
        if !taken {
            install(&["--removable", "--no-nvram"])?;
        }
        let entry = install(&["--bootloader-id=Lite"]);
        // On a whole disk the fallback path is enough; beside another system
        // the firmware needs the entry.
        if plan.mode != Mode::Erase {
            entry?;
        }
    }
    system.run("chroot", &[&root, "update-grub"], None)?;
    Ok(())
}

#[cfg(test)]
mod tests;
