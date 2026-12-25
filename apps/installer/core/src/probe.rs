//! Reading the machine: disks, hardware and the lists of the live system, plus
//! the check of a plan against them. Read only: `lsblk`, `parted print`, `/sys`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

use crate::plan::*;

/// Headroom for the MiB rounding the engine applies to the chosen free space.
const PLACEMENT_GUARD_BYTES: u64 = MIB;

pub const LSBLK_COLUMNS: &str = "NAME,PATH,TYPE,SIZE,MODEL,SERIAL,TRAN,RM,RO,MOUNTPOINTS,FSTYPE,PTTYPE,PARTUUID,UUID,LABEL,PARTTYPENAME,PARTFLAGS";

/// Partition starts and free spaces, from `parted -m unit B print free`.
#[derive(Default)]
pub struct DiskTable {
    pub free: Vec<FreeExtent>,
    pub starts: BTreeMap<u32, u64>,
}

pub fn parse_parted(text: &str) -> DiskTable {
    let bytes = |v: &str| v.trim().trim_end_matches(';').trim_end_matches('B').parse::<u64>().unwrap_or(0);
    let mut table = DiskTable::default();
    for line in text.lines() {
        let fields: Vec<&str> = line.split(':').collect();
        if fields.len() < 5 {
            continue;
        }
        let Ok(number) = fields[0].trim().parse::<u32>() else { continue };
        let (start, end) = (bytes(fields[1]), bytes(fields[2]));
        let size = bytes(fields[3]).max(end.saturating_sub(start));
        if fields[4].trim_end_matches(';') == "free" {
            // Slivers left by alignment are not spaces anything fits in.
            if size >= MIB {
                table.free.push(FreeExtent { start_bytes: start, size_bytes: size });
            }
        } else {
            table.starts.insert(number, start);
        }
    }
    table
}

/// `sda2` -> 2, `nvme0n1p2` -> 2, with the whole disk's name.
fn partition_number(name: &str, disk: &str) -> Option<u32> {
    let rest = name.strip_prefix(disk)?;
    rest.strip_prefix('p').unwrap_or(rest).parse().ok()
}

fn string(node: &Value, key: &str) -> String {
    node.get(key).and_then(Value::as_str).unwrap_or_default().trim().to_string()
}

fn number(node: &Value, key: &str) -> u64 {
    match node.get(key) {
        Some(Value::Number(n)) => n.as_u64().unwrap_or(0),
        Some(Value::String(s)) => s.parse().unwrap_or(0),
        _ => 0,
    }
}

fn flag(node: &Value, key: &str) -> bool {
    match node.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_u64().unwrap_or(0) != 0,
        Some(Value::String(s)) => matches!(s.as_str(), "1" | "true" | "yes"),
        _ => false,
    }
}

fn words(node: &Value, key: &str) -> Vec<String> {
    let split = |s: &str| s.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect::<Vec<_>>();
    match node.get(key) {
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).flat_map(split).collect(),
        Some(Value::String(s)) => split(s),
        _ => Vec::new(),
    }
}

fn parse_node(node: &Value, holders: &dyn Fn(&str) -> Vec<String>) -> DiskInfo {
    let name = string(node, "name");
    let path = Some(string(node, "path")).filter(|p| !p.is_empty()).unwrap_or_else(|| format!("/dev/{name}"));
    let children = node.get("children").and_then(Value::as_array).map(|a| a.iter().map(|n| parse_node(n, holders)).collect()).unwrap_or_default();
    DiskInfo {
        path,
        kind: string(node, "type"),
        size_bytes: number(node, "size"),
        start_bytes: 0,
        model: string(node, "model"),
        serial: string(node, "serial"),
        tran: string(node, "tran"),
        removable: flag(node, "rm"),
        read_only: flag(node, "ro"),
        mountpoints: words(node, "mountpoints"),
        fstype: string(node, "fstype"),
        pttype: string(node, "pttype"),
        partuuid: string(node, "partuuid"),
        uuid: string(node, "uuid"),
        label: string(node, "label"),
        parttypename: string(node, "parttypename"),
        partflags: words(node, "partflags"),
        holders: holders(&name),
        free_extents: Vec::new(),
        children,
        name,
    }
}

/// Whole disks from `lsblk -J -b` output; `table` gives a disk's `parted`
/// output and `holders` the device-mapper or RAID users of a node. Loop, RAM,
/// optical and compressed-memory devices are left out.
pub fn parse_disks(lsblk: &str, table: &dyn Fn(&str) -> Option<String>, holders: &dyn Fn(&str) -> Vec<String>) -> Result<Vec<DiskInfo>, String> {
    let value: Value = serde_json::from_str(lsblk).map_err(|e| format!("invalid lsblk JSON: {e}"))?;
    let nodes = value.get("blockdevices").and_then(Value::as_array).ok_or("lsblk listed no devices")?;
    let mut disks = Vec::new();
    for node in nodes {
        let mut disk = parse_node(node, holders);
        if disk.kind != "disk" || disk.name.starts_with("zram") || disk.name.starts_with("ram") || disk.size_bytes == 0 {
            continue;
        }
        let layout = table(&disk.path).map(|t| parse_parted(&t)).unwrap_or_default();
        disk.free_extents = layout.free;
        let name = disk.name.clone();
        for child in &mut disk.children {
            if let Some(start) = partition_number(&child.name, &name).and_then(|n| layout.starts.get(&n)) {
                child.start_bytes = *start;
            }
        }
        disks.push(disk);
    }
    Ok(disks)
}

fn output(command: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(command).args(args).env("LC_ALL", "C").output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn lines(command: &str, args: &[&str]) -> Vec<String> {
    output(command, args).map(|s| s.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect()).unwrap_or_default()
}

fn read(path: impl AsRef<Path>) -> String {
    fs::read_to_string(path).map(|v| v.trim().to_string()).unwrap_or_default()
}

/// The real machine. Needs root for `parted` to see the free spaces.
pub fn probe() -> Result<ProbeResponse, String> {
    let lsblk = output("lsblk", &["-J", "-b", "-o", LSBLK_COLUMNS]).ok_or("cannot run lsblk")?;
    let table = |path: &str| output("parted", &["-m", "-s", path, "unit", "B", "print", "free"]);
    let holders = |name: &str| {
        let mut h: Vec<String> = fs::read_dir(format!("/sys/class/block/{name}/holders")).map(|d| d.flatten().filter_map(|e| e.file_name().into_string().ok()).collect()).unwrap_or_default();
        h.sort();
        h
    };
    Ok(ProbeResponse { disks: parse_disks(&lsblk, &table, &holders)?, hardware: hardware() })
}

pub fn hardware() -> HardwareInfo {
    let (nvidia, hybrid) = graphics();
    HardwareInfo {
        nvidia,
        hybrid,
        vendor: read("/sys/class/dmi/id/sys_vendor"),
        product: read("/sys/class/dmi/id/product_name"),
        board: read("/sys/class/dmi/id/board_name"),
        is_t2: detects_t2(),
        wireless_firmware: fs::read_dir("/lib/firmware/brcm")
            .map(|d| d.flatten().any(|e| crate::engine::is_apple_wireless_firmware(&e.file_name().to_string_lossy())))
            .unwrap_or(false),
        uefi: Path::new("/sys/firmware/efi").exists(),
        strata: lite_ai::strata::capable(Path::new("/")),
        live_medium: live_medium_device(),
    }
}

/// The NVIDIA card, and whether another one draws beside it.
fn graphics() -> (Option<String>, bool) {
    let cards: Vec<(String, String)> = fs::read_dir("/sys/bus/pci/devices")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| read(e.path().join("class")).starts_with("0x03"))
        .map(|e| (read(e.path().join("vendor")), e.file_name().to_string_lossy().into_owned()))
        .collect();
    let nvidia = cards.iter().find(|c| c.0 == "0x10de").map(|(_, slot)| output("lspci", &["-s", slot]).and_then(|l| card_name(&l)).unwrap_or_else(|| "NVIDIA".into()));
    let hybrid = nvidia.is_some() && cards.iter().any(|c| c.0 != "0x10de");
    (nvidia, hybrid)
}

/// The name of a card in a line of `lspci`: what people call it is in brackets.
pub fn card_name(line: &str) -> Option<String> {
    let name = line.lines().next()?.split_once(": ")?.1.split(" (rev").next()?.trim();
    let short = name.rsplit_once('[').and_then(|(_, n)| n.split_once(']')).map(|(n, _)| format!("NVIDIA {n}"));
    Some(short.unwrap_or_else(|| name.to_string())).filter(|n| !n.is_empty())
}

/// The Apple T2 bridge on the PCI bus.
fn detects_t2() -> bool {
    let Ok(entries) = fs::read_dir("/sys/bus/pci/devices") else { return false };
    entries.flatten().any(|e| read(e.path().join("vendor")) == "0x106b" && matches!(read(e.path().join("device")).as_str(), "0x1801" | "0x1802"))
}

fn live_medium_device() -> Option<String> {
    let mountinfo = fs::read_to_string("/proc/self/mountinfo").ok()?;
    let source = mountinfo.lines().find_map(|line| {
        let (before, after) = line.split_once(" - ")?;
        (before.split_whitespace().nth(4) == Some("/run/live/medium")).then(|| after.split_whitespace().nth(1))?
    })?;
    source.starts_with("/dev/").then(|| fs::canonicalize(source).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| source.to_string()))
}

pub fn canonical_locale(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() || matches!(value, "C" | "POSIX") {
        return None;
    }
    let lower = value.to_ascii_lowercase();
    if lower.ends_with(".utf8") || lower.ends_with(".utf-8") {
        return Some(format!("{}.UTF-8", value.split('.').next().unwrap_or(value)));
    }
    (!value.contains('.')).then(|| format!("{value}.UTF-8"))
}

pub fn parse_xkb_layouts(text: &str, layouts: &mut BTreeSet<String>) {
    let mut in_layout = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('!') {
            in_layout = line == "! layout";
        } else if let (true, Some(name)) = (in_layout, line.split_whitespace().next()) {
            layouts.insert(name.to_string());
        }
    }
}

fn setting(path: &str, key: &str) -> Option<String> {
    read(path).lines().find_map(|l| l.trim().strip_prefix(key).map(|v| v.trim_matches(['"', '\'']).to_string())).filter(|v| !v.is_empty())
}

/// The locales, keyboard layouts and time zones of the live system. The
/// defaults are read from its files; the window prefers its own session's.
pub fn system_options() -> SystemOptions {
    let default_locale = setting("/etc/default/locale", "LANG=").and_then(|l| canonical_locale(&l)).unwrap_or_else(|| "en_US.UTF-8".into());
    let default_keyboard = setting("/etc/default/keyboard", "XKBLAYOUT=").and_then(|l| l.split(',').next().map(str::to_string)).unwrap_or_else(|| "us".into());
    let default_timezone = Some(read("/etc/timezone")).filter(|z| !z.is_empty()).unwrap_or_else(|| "UTC".into());

    let mut locales = BTreeSet::new();
    for line in read("/usr/share/i18n/SUPPORTED").lines() {
        let mut f = line.split_whitespace();
        if let (Some(locale), Some("UTF-8")) = (f.next(), f.next()) {
            locales.extend(canonical_locale(locale));
        }
    }
    locales.extend(lines("locale", &["-a"]).iter().filter_map(|l| canonical_locale(l)));
    locales.insert(default_locale.clone());

    let mut keyboards = BTreeSet::new();
    parse_xkb_layouts(&read("/usr/share/X11/xkb/rules/evdev.lst"), &mut keyboards);
    keyboards.insert(default_keyboard.clone());

    let mut timezones: BTreeSet<String> = read("/usr/share/zoneinfo/zone.tab")
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_whitespace().nth(2).map(str::to_string))
        .collect();
    timezones.insert(default_timezone.clone());

    SystemOptions {
        locales: locales.into_iter().collect(),
        keyboards: keyboards.into_iter().collect(),
        timezones: timezones.into_iter().collect(),
        default_locale,
        default_keyboard,
        default_timezone,
    }
}

/// The language and the country of a locale: `it_IT.UTF-8` is `it` and `IT`.
pub fn locale_parts(locale: &str) -> Option<(&str, &str)> {
    locale.split(['.', '@']).next()?.split_once('_')
}

/// The keyboard layout most used with a language in a country.
pub fn layout_for(language: &str, country: &str) -> String {
    match (language, country) {
        ("en", "GB") => "gb",
        ("en", "IE") => "ie",
        ("en", _) => "us",
        ("es", c) if c != "ES" => "latam",
        ("ar", _) => "ara",
        _ => return country.to_lowercase(),
    }
    .to_string()
}

/// The first time zone of a country in the text of `zone.tab`: the most populous.
pub fn zone_of(table: &str, country: &str) -> Option<String> {
    table.lines().filter(|l| !l.starts_with('#')).map(|l| l.split('\t')).find_map(|mut l| (l.next() == Some(country)).then(|| l.nth(1)).flatten()).map(str::to_string)
}

/// "Italian (Italy)" for it_IT.UTF-8, as glibc's own description of the locale names it.
pub fn locale_name(locale: &str) -> Option<String> {
    let (name, _) = locale.split_once('.').unwrap_or((locale, ""));
    let safe = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || "_@".contains(c));
    locale_title(&fs::read_to_string(Path::new("/usr/share/i18n/locales").join(name)).ok().filter(|_| safe)?)
}

fn locale_title(text: &str) -> Option<String> {
    let field = |key: &str| {
        let value = text.lines().find_map(|l| l.strip_prefix(key).filter(|r| r.starts_with([' ', '\t'])))?.trim().trim_matches('"');
        (!value.is_empty()).then(|| value.to_string())
    };
    let language = field("language")?;
    Some(match field("territory") {
        Some(place) => format!("{language} ({place})"),
        None => language,
    })
}

/// Checks `plan` against a fresh probe. Everything refused here is refused
/// whatever the window showed.
pub fn validate(plan: &InstallPlan, probe: &ProbeResponse) -> ValidationResult {
    let mut errors = plan.basic_errors();
    let Some(target) = probe.disks.iter().find(|d| d.path == plan.target.path) else {
        errors.push(format!("target disk {} was not found in a fresh probe", plan.target.path));
        return ValidationResult { ok: false, errors };
    };
    for reason in target.reasons(plan.mode, probe.hardware.live_medium.as_deref()) {
        errors.push(format!("the target disk cannot be used: {}", reason.key()));
    }
    if !probe.hardware.uefi {
        errors.push("UEFI firmware is required for this installer build".into());
    }
    if plan.target.serial != target.serial || plan.target.model != target.model || plan.target.size_bytes != target.size_bytes {
        errors.push("the target disk changed since it was chosen".into());
    }
    if plan.mode != Mode::Erase && target.pttype != "gpt" {
        errors.push("this mode needs a GPT partition table already on the disk".into());
    }
    match plan.mode {
        Mode::Erase => {}
        Mode::Existing => {
            let find = |r: &Option<PartitionRef>| r.as_ref().and_then(|r| target.children.iter().find(|c| r.matches(c)));
            match (find(&plan.target_partition), find(&plan.esp_partition)) {
                (Some(root), Some(esp)) => {
                    if !root.root_candidate() {
                        errors.push(format!("{} cannot take the system (in use, too small or not ext4 or blank)", root.path));
                    }
                    if target.usable_esp().is_none() || esp.fstype != "vfat" || root.path == esp.path {
                        errors.push(format!("{} is not a usable EFI system partition", esp.path));
                    }
                }
                _ => errors.push("the chosen partitions are no longer on the disk".into()),
            }
        }
        Mode::Manual => match plan.free_extent.and_then(|c| target.free_extents.iter().find(|e| e.start_bytes == c.start_bytes).map(|e| (c, *e))) {
            Some((chosen, found)) => {
                let sum: u64 = plan.partitions.iter().map(|p| p.size_bytes).sum();
                if found.size_bytes < chosen.size_bytes || sum > found.size_bytes.saturating_sub(PLACEMENT_GUARD_BYTES) {
                    errors.push("the planned partitions no longer fit the chosen free space".into());
                }
            }
            None => errors.push("the chosen free space is no longer available; refresh the disk list".into()),
        },
    }
    if plan.nvidia && probe.hardware.nvidia.is_none() {
        errors.push("the NVIDIA driver was asked for on a machine without an NVIDIA card".into());
    }
    if plan.is_t2() && !probe.hardware.is_t2 {
        errors.push("the T2 profile was requested on a machine without the T2 chip".into());
    }
    ValidationResult { ok: errors.is_empty(), errors }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim;

    #[test]
    fn parted_gives_starts_and_free_spaces() {
        let t = parse_parted("BYT;\n/dev/x:2000B:scsi:512:4096:gpt:ATA:;\n1:1048576B:537919487B:536870912B:fat32:EFI:boot, esp;\n1:537919488B:2147483647B:1609564160B:free;\n1:17408B:1048575B:1031168B:free;\n");
        assert_eq!(t.starts.get(&1), Some(&1_048_576));
        assert_eq!(t.free.len(), 1, "alignment slivers are left out");
        assert_eq!(t.free[0].start_bytes, 537_919_488);
    }

    #[test]
    fn cards_are_called_what_people_call_them() {
        assert_eq!(card_name("01:00.0 VGA compatible controller: NVIDIA Corporation AD107M [GeForce RTX 4060 Max-Q / Mobile] (rev a1)").as_deref(), Some("NVIDIA GeForce RTX 4060 Max-Q / Mobile"));
        assert_eq!(card_name("01:00.0 3D controller: NVIDIA Corporation Device 2d04 (rev a1)").as_deref(), Some("NVIDIA Corporation Device 2d04"));
        assert_eq!(card_name(""), None);
    }

    #[test]
    fn partition_numbers_follow_the_disk_name() {
        assert_eq!(partition_number("sda2", "sda"), Some(2));
        assert_eq!(partition_number("nvme0n1p12", "nvme0n1"), Some(12));
        assert_eq!(partition_number("mmcblk0p1", "mmcblk0"), Some(1));
        assert_eq!(partition_number("sda", "sda"), None);
    }

    #[test]
    fn fixtures_parse_and_hide_virtual_devices() {
        let pc = sim::machine("pc").unwrap();
        assert!(pc.disks.iter().all(|d| !d.name.starts_with("zram") && !d.name.starts_with("loop")));
        let ssd = &pc.disks[0];
        assert!(ssd.children.iter().all(|c| c.start_bytes > 0));
        assert!(!ssd.free_extents.is_empty());
    }

    #[test]
    fn a_plan_is_held_against_the_probe() {
        let probe = sim::machine("pc").unwrap();
        let disk = &probe.disks[0];
        let mut plan = crate::plan::InstallPlan {
            mode: Mode::Manual,
            target: TargetDisk { path: disk.path.clone(), serial: disk.serial.clone(), model: disk.model.clone(), size_bytes: disk.size_bytes },
            free_extent: disk.free_extents.iter().copied().max_by_key(|e| e.size_bytes),
            partitions: vec![PartitionSpec { role: Role::Esp, size_bytes: 512 * MIB }, PartitionSpec { role: Role::Root, size_bytes: 30 * GIB }],
            profile: PROFILE_GENERIC.into(),
            locale: "en_US.UTF-8".into(),
            keyboard: "us".into(),
            timezone: "UTC".into(),
            full_name: "Ada".into(),
            username: "ada".into(),
            password: "correct-horse".into(),
            hostname: "lite".into(),
            ..Default::default()
        };
        assert_eq!(validate(&plan, &probe).errors, Vec::<String>::new());
        plan.target.serial = "other".into();
        assert!(!validate(&plan, &probe).ok);
        plan.target.serial = disk.serial.clone();
        plan.profile = PROFILE_T2.into();
        assert!(!validate(&plan, &probe).ok);
        plan.profile = PROFILE_GENERIC.into();
        let mut moved = probe.clone();
        moved.disks[0].free_extents.clear();
        assert!(!validate(&plan, &moved).ok);
        let mut bios = probe.clone();
        bios.hardware.uefi = false;
        assert!(!validate(&plan, &bios).ok);
    }

    #[test]
    fn locales_and_layouts_are_normalised() {
        assert_eq!(canonical_locale("en_US.utf8"), Some("en_US.UTF-8".into()));
        assert_eq!(canonical_locale("C"), None);
        let mut l = BTreeSet::new();
        parse_xkb_layouts("! layout\n  us  English (US)\n  it  Italian\n! variant\n  intl us: x\n", &mut l);
        assert_eq!(l.into_iter().collect::<Vec<_>>(), ["it", "us"]);
    }
}
