//! The engine against a system that only records the commands; its files go to
//! a temporary folder. No device is opened.

use super::*;

#[derive(Default)]
struct Fake {
    log: Vec<String>,
    stdin: Vec<String>,
    numbers: BTreeSet<u32>,
    packages: &'static str,
    fail: Option<&'static str>,
}

impl System for Fake {
    fn run(&mut self, program: &str, args: &[&str], stdin: Option<&str>) -> Result<String, String> {
        let line = format!("{program} {}", args.join(" "));
        self.log.push(line.clone());
        self.stdin.extend(stdin.map(str::to_string));
        if self.fail.is_some_and(|f| line.contains(f)) {
            return Err(format!("{line} failed"));
        }
        if program == "parted" && args.contains(&"mklabel") {
            self.numbers.clear();
        }
        if program == "parted" && args.contains(&"mkpart") {
            // As parted does: the lowest number not in use.
            let n = (1..).find(|n| !self.numbers.contains(n)).unwrap();
            self.numbers.insert(n);
        }
        Ok(match program {
            "parted" if args.last() == Some(&"print") => self.numbers.iter().map(|n| format!("{n}:1MiB:2MiB:1MiB:::;\n")).collect(),
            "blkid" => format!("uuid-of-{}", args.last().unwrap().rsplit('/').next().unwrap()),
            "chroot" if args.get(1) == Some(&"dpkg-query") => self.packages.to_string(),
            "chroot" if args.get(1) == Some(&"nvidia-detect") => "It is recommended to install the\n    nvidia-driver\npackage.".into(),
            "chroot" if args.get(1) == Some(&"dkms") => "nvidia/550.163.01, 6.12.0-amd64, x86_64: installed".into(),
            _ => String::new(),
        })
    }
}

fn scratch(name: &str, kernels: &[&str]) -> Paths {
    let base = std::env::temp_dir().join(format!("lite-installer-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let paths = Paths { target: base.join("target"), source: base.join("source"), medium: base.join("medium"), root: base.join("live") };
    for k in kernels {
        fs::create_dir_all(paths.target.join("lib/modules").join(k)).unwrap();
    }
    fs::create_dir_all(paths.target.join("etc/ssh")).unwrap();
    fs::create_dir_all(&paths.medium).unwrap();
    fs::write(paths.medium.join("vmlinuz"), "k").unwrap();
    fs::write(paths.medium.join("vmlinuz-t2"), "k").unwrap();
    paths
}

fn plan(mode: Mode) -> InstallPlan {
    let mut p = crate::plan::tests::plan();
    p.mode = mode;
    p.partitions = vec![
        PartitionSpec { role: Role::Esp, size_bytes: 512 * MIB },
        PartitionSpec { role: Role::Swap, size_bytes: 4 * GIB },
        PartitionSpec { role: Role::Root, size_bytes: 30 * GIB },
    ];
    if mode == Mode::Manual {
        p.free_extent = Some(FreeExtent { start_bytes: 100 * GIB, size_bytes: 60 * GIB });
    }
    if mode == Mode::Existing {
        p.partitions.clear();
        let r = |path: &str| Some(PartitionRef { path: path.into(), ..Default::default() });
        p.target_partition = r("/dev/nvme0n1p4");
        p.esp_partition = r("/dev/nvme0n1p1");
    }
    p
}

fn install(plan: &InstallPlan, fake: &mut Fake, paths: &Paths) -> Result<Vec<String>, String> {
    let mut stages = Vec::new();
    apply(plan, fake, paths, &AtomicBool::new(false), &mut |s, _| stages.push(s.to_string()))?;
    Ok(stages)
}

fn index(log: &[String], what: &str) -> usize {
    log.iter().position(|l| l.contains(what)).unwrap_or_else(|| panic!("no `{what}` in {log:#?}"))
}

#[test]
fn a_whole_disk_install_runs_in_order() {
    let paths = scratch("erase", &["6.12.0-amd64", "6.9.0-t2"]);
    fs::write(paths.target.join("etc/ssh/ssh_host_rsa_key"), "live").unwrap();
    let mut fake = Fake { packages: "bash\nlive-boot\nlive-config\nlite-installer\nlinux-image-6.12.0-amd64\nlinux-image-6.9.0-t2\nlinux-t2-lts\nt2fanrd\n", ..Default::default() };
    for f in [T2_FILES[0], T2_FILES[5]] {
        write(&paths.target, f, "").unwrap();
    }
    let stages = install(&plan(Mode::Erase), &mut fake, &paths).unwrap();
    assert_eq!(stages, STAGES.map(|s| s.0).into_iter().filter(|s| *s != "driver").collect::<Vec<_>>());
    let log = &fake.log;
    assert!(index(log, "wipefs -a /dev/nvme0n1") < index(log, "mklabel gpt"));
    assert!(log.iter().any(|l| l.ends_with("mkpart root ext4 4609 100%")));
    assert!(index(log, "mkfs.vfat -F32 -n LITEESP /dev/nvme0n1p1") < index(log, "rsync"));
    assert!(log.iter().any(|l| l.ends_with("mkfs.ext4 -F -L LITEROOT /dev/nvme0n1p3")));
    assert!(log.iter().any(|l| l.ends_with("dpkg --purge live-boot live-config lite-installer linux-image-6.9.0-t2 linux-t2-lts t2fanrd")));
    assert!(index(log, "dpkg --purge") < index(log, "apt-get autoremove"));
    assert!(!paths.target.join(SYSTEMCTL.0).exists(), "only while the packages go");
    assert!(!T2_FILES.iter().any(|f| paths.target.join(f).exists()));
    assert!(index(log, "dpkg --purge") < index(log, "mkinitramfs -o /boot/initrd.img-6.12.0-amd64"));
    assert!(index(log, "--removable --no-nvram") < index(log, "update-grub"));
    let grub = fs::read_to_string(paths.target.join("etc/default/grub.d/lite.cfg")).unwrap();
    assert!(grub.contains("GRUB_THEME=/boot/grub/themes/lite/theme.txt\n") && grub.contains("\"quiet splash\"\n") && grub.lines().count() == 6);
    assert!(index(log, "ssh-keygen -A") > 0);
    assert_eq!(fake.stdin, ["ada:correct-horse\n"]);
    assert!(!log.iter().any(|l| l.contains("correct-horse")), "the password never goes in an argument");
    // Everything mounted is unmounted again, newest first.
    let mounts = log.iter().filter(|l| l.starts_with("mount ")).count();
    assert_eq!(log.iter().filter(|l| l.starts_with("umount ")).count(), mounts);
    assert!(log.last().unwrap().ends_with("/source"));
    let t = &paths.target;
    assert!(fs::read_to_string(t.join("etc/fstab")).unwrap().contains("UUID=uuid-of-nvme0n1p2 none swap"));
    assert_eq!(fs::read_to_string(t.join("etc/hostname")).unwrap(), "ada-lite\n");
    assert!(fs::read_to_string(t.join("etc/greetd/config.toml")).unwrap().contains("lite-greeter"));
    assert!(!t.join("etc/ssh/ssh_host_rsa_key").exists());
    let _ = fs::remove_dir_all(t.parent().unwrap());
}

#[test]
fn free_space_takes_the_numbers_parted_gives() {
    let paths = scratch("manual", &["6.12.0-amd64"]);
    let mut fake = Fake { numbers: [1, 3].into(), ..Default::default() };
    install(&plan(Mode::Manual), &mut fake, &paths).unwrap();
    let log = &fake.log;
    assert!(!log.iter().any(|l| l.contains("wipefs") || l.contains("mklabel")));
    // Numbers 2, 4 and 5 are free, not 4, 5 and 6.
    assert!(log.iter().any(|l| l.contains("mkfs.vfat") && l.ends_with("nvme0n1p2")));
    assert!(log.iter().any(|l| l.contains("mkswap") && l.ends_with("nvme0n1p4")));
    assert!(log.iter().any(|l| l.contains("mkfs.ext4") && l.ends_with("nvme0n1p5")));
    assert!(log.iter().any(|l| l.ends_with("mkpart esp fat32 102400 102912")));
    assert!(log.iter().any(|l| l.ends_with("set 2 esp on")));
    let _ = fs::remove_dir_all(paths.target.parent().unwrap());
}

#[test]
fn a_reused_startup_partition_keeps_what_is_on_it() {
    let paths = scratch("existing", &["6.12.0-amd64"]);
    fs::create_dir_all(paths.target.join("boot/efi/EFI/BOOT")).unwrap();
    fs::write(paths.target.join("boot/efi/EFI/BOOT/BOOTX64.EFI"), "other").unwrap();
    let mut fake = Fake::default();
    install(&plan(Mode::Existing), &mut fake, &paths).unwrap();
    let log = &fake.log;
    assert!(!log.iter().any(|l| l.contains("mkfs.vfat") || l.contains("mkpart") || l.contains("wipefs")));
    assert!(!log.iter().any(|l| l.contains("--removable")));
    assert!(log.iter().any(|l| l.contains("--bootloader-id=Lite")));
    let _ = fs::remove_dir_all(paths.target.parent().unwrap());
}

#[test]
fn a_t2_mac_boots_its_own_kernel_and_keeps_its_firmware() {
    let paths = scratch("t2", &["6.12.0-amd64", "6.9.0-t2"]);
    fs::create_dir_all(paths.root.join(LIVE_FIRMWARE)).unwrap();
    for f in ["brcmfmac4364b3-pcie.apple,borneo.bin", "brcmfmac43430-sdio.bin"] {
        fs::write(paths.root.join(LIVE_FIRMWARE).join(f), "fw").unwrap();
    }
    let mut p = plan(Mode::Manual);
    p.profile = PROFILE_T2.into();
    write(&paths.target, T2_FILES[0], "").unwrap();
    write(&paths.target, "usr/lib/lite/t2/setup", "").unwrap();
    let mut fake = Fake { packages: "linux-image-6.12.0-amd64\nlinux-image-6.9.0-t2\nt2fanrd\n", ..Default::default() };
    install(&p, &mut fake, &paths).unwrap();
    assert!(fake.log.iter().any(|l| l.ends_with("dpkg --purge linux-image-6.12.0-amd64")));
    assert!(paths.target.join(T2_FILES[0]).exists() && !fake.log.iter().any(|l| l.contains("autoremove")));
    assert!(fake.log.iter().any(|l| l.contains("mkinitramfs") && l.ends_with("6.9.0-t2")));
    assert!(index(&fake.log, "/usr/lib/lite/t2/setup --install") < index(&fake.log, "mkinitramfs"));
    assert!(!fake.log.iter().any(|l| l.contains("--bootloader-id")));
    let firmware = paths.target.join(LIVE_FIRMWARE);
    assert!(firmware.join("brcmfmac4364b3-pcie.apple,borneo.bin").exists() && !firmware.join("brcmfmac43430-sdio.bin").exists());
    let _ = fs::remove_dir_all(paths.target.parent().unwrap());
}

#[test]
fn a_failure_or_a_cancel_undoes_the_mounts() {
    let paths = scratch("fail", &["6.12.0-amd64"]);
    let mut fake = Fake { fail: Some("rsync"), ..Default::default() };
    assert!(install(&plan(Mode::Erase), &mut fake, &paths).unwrap_err().contains("rsync"));
    let mounts = fake.log.iter().filter(|l| l.starts_with("mount ")).count();
    assert_eq!(fake.log.iter().filter(|l| l.starts_with("umount ")).count(), mounts);
    assert!(fake.log.iter().any(|l| l.starts_with("swapoff")));

    let mut fake = Fake::default();
    let cancel = AtomicBool::new(true);
    assert_eq!(apply(&plan(Mode::Erase), &mut fake, &paths, &cancel, &mut |_, _| {}).unwrap_err(), "cancelled");
    assert!(fake.log.is_empty(), "cancelled before anything ran");
    let _ = fs::remove_dir_all(paths.target.parent().unwrap());
}

#[test]
fn partition_paths() {
    assert_eq!(part_path("/dev/sda", 2), "/dev/sda2");
    assert_eq!(part_path("/dev/nvme0n1", 2), "/dev/nvme0n1p2");
    assert_eq!(part_path("/dev/mmcblk0", 1), "/dev/mmcblk0p1");
}

#[test]
fn nvidias_driver_goes_in_and_out_again_when_it_fails() {
    let mut p = plan(Mode::Erase);
    (p.nvidia, p.nvidia_license) = (true, true);
    for fail in [None, Some("install linux-image-amd64"), Some("-q -o Acquire")] {
        let paths = scratch("nvidia", &["6.12.0-amd64"]);
        fs::write(paths.target.join("etc/resolv.conf"), "own").unwrap();
        let mut fake = Fake { fail, ..Default::default() };
        let warning = apply(&p, &mut fake, &paths, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        assert_eq!(warning.is_some(), fail.is_some(), "the system is installed all the same");
        let t = &paths.target;
        assert_eq!(t.join(NVIDIA_OPTIONS).exists(), fail.is_none());
        assert_eq!(t.join(NVIDIA_SOURCES).exists(), fail.is_none());
        assert_eq!(fs::read_to_string(t.join("etc/resolv.conf")).unwrap(), "own");
        assert!(!t.join("usr/sbin/policy-rc.d").exists());
        assert!(index(&fake.log, "nvidia") < index(&fake.log, "update-grub"));
        let _ = fs::remove_dir_all(t.parent().unwrap());
    }
}

#[test]
fn the_assistant_starts_as_chosen() {
    let first = |assistant, songs| First { assistant, songs, ..Default::default() };
    for (choice, off, waits) in [(first(Assistant::Off, true), true, false), (first(Assistant::Later, false), false, false), (first(Assistant::Later, true), false, true), (first(Assistant::Ollama, false), false, true)] {
        let mut p = plan(Mode::Erase);
        p.ai = choice;
        let paths = scratch("assistant", &["6.12.0-amd64"]);
        let mut fake = Fake::default();
        install(&p, &mut fake, &paths).unwrap();
        let home = paths.target.join("home/ada/.config/lite");
        assert_eq!((home.join("ai.json").exists(), home.join("voice.json").exists(), home.join("first-ai.json").exists()), (off, off, waits));
        assert_eq!(fake.log.iter().any(|l| l.contains("chown -R ada:ada /home/ada/.config")), off || waits);
        let _ = fs::remove_dir_all(paths.target.parent().unwrap());
    }
}
