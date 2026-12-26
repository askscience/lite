//! What the window asks the helper to do, and the rules both follow. The helper
//! checks every plan again against a fresh probe, so the window cannot widen them.

use serde::{Deserialize, Serialize};

pub const PROFILE_GENERIC: &str = "generic";
pub const PROFILE_T2: &str = "t2";

pub const GIB: u64 = 1024 * 1024 * 1024;
pub const MIB: u64 = 1024 * 1024;
pub const MIN_ROOT_BYTES: u64 = 20 * GIB;
/// The smallest disk the installer accepts.
pub const MIN_DISK_BYTES: u64 = 8 * GIB;
const ESP_MIN_BYTES: u64 = 512 * MIB;
const ESP_MAX_BYTES: u64 = GIB;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// The whole disk, a new partition table.
    #[default]
    Erase,
    /// One existing partition becomes the system; its EFI partition is reused.
    Existing,
    /// New partitions in one free space; nothing that exists is touched.
    Manual,
}

/// DMI and hardware facts of the machine.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct HardwareInfo {
    pub vendor: String,
    pub product: String,
    pub board: String,
    pub is_t2: bool,
    /// T2 Macs: the Wi-Fi and Bluetooth firmware was found in the live session
    /// (read from this Mac's macOS; never shipped).
    pub wireless_firmware: bool,
    pub uefi: bool,
    /// The model of an NVIDIA card, when there is one.
    pub nvidia: Option<String>,
    /// Another card draws too (a laptop).
    pub hybrid: bool,
    /// Device behind `/run/live/medium`.
    pub live_medium: Option<String>,
}

/// The AI the new account starts with. All of it can be changed later in Settings.
pub use lite_ai::first::{Assistant, First};

/// One `lsblk` node: a whole disk, its partitions in `children`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct DiskInfo {
    pub name: String,
    pub path: String,
    pub kind: String,
    pub size_bytes: u64,
    /// Offset on the disk; `0` when unknown.
    pub start_bytes: u64,
    pub model: String,
    pub serial: String,
    pub tran: String,
    pub removable: bool,
    pub read_only: bool,
    pub mountpoints: Vec<String>,
    pub fstype: String,
    pub pttype: String,
    pub partuuid: String,
    pub uuid: String,
    pub label: String,
    pub parttypename: String,
    pub partflags: Vec<String>,
    pub holders: Vec<String>,
    pub free_extents: Vec<FreeExtent>,
    pub children: Vec<DiskInfo>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct FreeExtent {
    pub start_bytes: u64,
    pub size_bytes: u64,
}

/// Why a disk cannot be used. [`Reason::key`] is the catalogue's name for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Removable,
    ReadOnly,
    Loop,
    Optical,
    Mounted,
    Apple,
    Busy,
    Live,
    Serial,
    Small,
    Table,
}

impl Reason {
    pub fn key(self) -> &'static str {
        match self {
            Reason::Removable => "removable",
            Reason::ReadOnly => "readOnly",
            Reason::Loop => "loop",
            Reason::Optical => "optical",
            Reason::Mounted => "mounted",
            Reason::Apple => "apple",
            Reason::Busy => "busy",
            Reason::Live => "live",
            Reason::Serial => "serial",
            Reason::Small => "small",
            Reason::Table => "table",
        }
    }
}

impl DiskInfo {
    /// True when this node or any descendant is mounted.
    pub fn has_mounts(&self) -> bool {
        !self.mountpoints.is_empty() || self.children.iter().any(DiskInfo::has_mounts)
    }

    pub fn paths(&self) -> Vec<String> {
        let mut out = vec![self.path.clone()];
        for child in &self.children {
            out.extend(child.paths());
        }
        out
    }

    fn fstype_lower(&self) -> String {
        self.fstype.to_ascii_lowercase()
    }

    fn typename_lower(&self) -> String {
        self.parttypename.to_ascii_lowercase()
    }

    /// An Apple (APFS/HFS) partition: never erased, never a root.
    pub fn is_apple(&self) -> bool {
        let fstype = self.fstype_lower();
        let typename = self.typename_lower();
        matches!(fstype.as_str(), "apfs" | "hfs" | "hfsplus") || typename.contains("apple apfs") || typename.contains("apple hfs")
    }

    /// An EFI system partition by its mark (flag or type), or a vfat one.
    pub fn is_esp(&self) -> bool {
        matches!(self.fstype_lower().as_str(), "vfat" | "fat32") || self.is_marked_esp()
    }

    fn is_marked_esp(&self) -> bool {
        self.partflags.iter().any(|f| f == "esp") || self.typename_lower().contains("efi")
    }

    pub fn is_swap(&self) -> bool {
        self.fstype_lower().contains("swap") || self.mountpoints.iter().any(|m| m == "[SWAP]") || self.typename_lower().contains("swap")
    }

    /// Belongs to something else and can never be the new root.
    pub fn is_foreign_root(&self) -> bool {
        let fstype = self.fstype_lower();
        let typename = self.typename_lower();
        !self.holders.is_empty()
            || matches!(fstype.as_str(), "vfat" | "fat32" | "swap" | "apfs" | "hfs" | "hfsplus" | "ntfs" | "bitlocker" | "crypto_luks" | "lvm2_member" | "linux_raid_member")
            || ["efi system", "linux swap", "lvm", "raid", "bitlocker"].iter().any(|t| typename.contains(t))
    }

    /// Can take the system in [`Mode::Existing`].
    pub fn root_candidate(&self) -> bool {
        self.mountpoints.is_empty()
            && self.holders.is_empty()
            && !self.is_apple()
            && !self.is_esp()
            && !self.is_swap()
            && !self.is_foreign_root()
            && (self.fstype.is_empty() || self.fstype == "ext4")
            && self.size_bytes >= MIN_ROOT_BYTES
    }

    /// The EFI system partition [`Mode::Existing`] reuses: vfat and marked as one.
    /// (A vfat data partition is not taken for it.)
    pub fn usable_esp(&self) -> Option<&DiskInfo> {
        self.children.iter().find(|p| p.fstype == "vfat" && p.is_marked_esp())
    }

    /// Why this disk cannot be used in `mode`; empty when it can. [`Mode::Manual`]
    /// and [`Mode::Existing`] also need a GPT table: they never write a new one.
    pub fn reasons(&self, mode: Mode, live_medium: Option<&str>) -> Vec<Reason> {
        let mut out = Vec::new();
        if self.removable {
            out.push(Reason::Removable);
        }
        if self.read_only {
            out.push(Reason::ReadOnly);
        }
        if self.kind == "loop" {
            out.push(Reason::Loop);
        }
        if self.kind == "rom" {
            out.push(Reason::Optical);
        }
        if mode == Mode::Erase {
            if self.has_mounts() {
                out.push(Reason::Mounted);
            }
            if self.children.iter().any(DiskInfo::is_apple) {
                out.push(Reason::Apple);
            }
            if !self.holders.is_empty() || self.children.iter().any(|c| !c.holders.is_empty()) {
                out.push(Reason::Busy);
            }
        }
        if let Some(live) = live_medium.filter(|l| !l.is_empty()) {
            if self.paths().iter().any(|p| p == live) {
                out.push(Reason::Live);
            }
        }
        if self.serial.trim().is_empty() {
            out.push(Reason::Serial);
        }
        if self.size_bytes < MIN_DISK_BYTES {
            out.push(Reason::Small);
        }
        // Erasing writes a new table whatever was there; beside other systems it must be GPT.
        // A file system over the whole disk has no table but is not empty.
        if mode != Mode::Erase && !matches!(self.pttype.as_str(), "" | "gpt") {
            out.push(Reason::Table);
        }
        out
    }
}

/// The disk the user chose; the helper matches it against a fresh probe.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct TargetDisk {
    pub path: String,
    pub serial: String,
    pub model: String,
    pub size_bytes: u64,
}

/// Stable identity of an existing partition.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct PartitionRef {
    pub disk_path: String,
    pub disk_serial: String,
    pub path: String,
    pub partuuid: String,
    pub uuid: String,
    pub size_bytes: u64,
    pub fstype: String,
}

impl PartitionRef {
    pub fn of(disk: &DiskInfo, part: &DiskInfo) -> Self {
        PartitionRef {
            disk_path: disk.path.clone(),
            disk_serial: disk.serial.clone(),
            path: part.path.clone(),
            partuuid: part.partuuid.clone(),
            uuid: part.uuid.clone(),
            size_bytes: part.size_bytes,
            fstype: part.fstype.clone(),
        }
    }

    pub fn matches(&self, part: &DiskInfo) -> bool {
        (self.path.is_empty() || part.path == self.path) && (self.partuuid.is_empty() || part.partuuid == self.partuuid) && (self.uuid.is_empty() || part.uuid == self.uuid)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Esp,
    Swap,
    Home,
    Root,
}

impl Role {
    pub fn name(self) -> &'static str {
        match self {
            Role::Esp => "esp",
            Role::Swap => "swap",
            Role::Home => "home",
            Role::Root => "root",
        }
    }
}

/// One partition to make, in the order they lie on the disk.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct PartitionSpec {
    pub role: Role,
    pub size_bytes: u64,
}

/// Everything the installer needs. The window never sends commands.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InstallPlan {
    pub mode: Mode,
    pub target: TargetDisk,
    pub target_partition: Option<PartitionRef>,
    pub esp_partition: Option<PartitionRef>,
    /// [`Mode::Manual`]: the free space the new partitions go in.
    pub free_extent: Option<FreeExtent>,
    pub partitions: Vec<PartitionSpec>,
    pub profile: String,
    pub locale: String,
    pub keyboard: String,
    pub timezone: String,
    pub full_name: String,
    pub username: String,
    pub password: String,
    pub hostname: String,
    pub ai: First,
    /// NVIDIA's own driver, downloaded from Debian. Needs `nvidia_license`.
    pub nvidia: bool,
    pub nvidia_license: bool,
}

impl InstallPlan {
    pub fn is_t2(&self) -> bool {
        self.profile == PROFILE_T2
    }

    /// Checks that need no disk. The helper adds the ones that do.
    pub fn basic_errors(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if !self.target.path.starts_with("/dev/") {
            errors.push("target disk path must be an absolute /dev/ path".into());
        }
        if self.target.size_bytes == 0 {
            errors.push("target disk size is missing".into());
        }
        if self.target.serial.trim().is_empty() {
            errors.push("target disk serial is required for destructive install".into());
        }
        if self.profile != PROFILE_GENERIC && self.profile != PROFILE_T2 {
            errors.push(format!("unknown kernel profile: {}", self.profile));
        }
        match self.mode {
            Mode::Erase => {
                if self.target_partition.is_some() || self.esp_partition.is_some() {
                    errors.push("erase mode cannot reference existing partitions".into());
                }
                if self.free_extent.is_some() {
                    errors.push("erase mode cannot target a free extent".into());
                }
                errors.extend(self.layout_errors(self.target.size_bytes));
            }
            Mode::Existing => {
                if !self.partitions.is_empty() || self.free_extent.is_some() {
                    errors.push("existing-partition mode cannot create partitions".into());
                }
                match (&self.target_partition, &self.esp_partition) {
                    (Some(root), Some(esp)) => {
                        errors.extend(self.ref_errors(root, "root"));
                        errors.extend(self.ref_errors(esp, "EFI system"));
                        if !root.fstype.is_empty() && root.fstype != "ext4" {
                            errors.push(format!("existing root partition must be ext4 or blank, got {}", root.fstype));
                        }
                        if esp.fstype != "vfat" {
                            errors.push(format!("EFI system partition must be vfat, got {}", esp.fstype));
                        }
                        if root.path == esp.path {
                            errors.push("root and EFI system partitions must differ".into());
                        }
                    }
                    _ => errors.push("existing-partition mode requires a root and an EFI system partition".into()),
                }
            }
            Mode::Manual => {
                if self.target_partition.is_some() || self.esp_partition.is_some() {
                    errors.push("manual mode cannot reference a single target partition".into());
                }
                match self.free_extent {
                    Some(e) if e.size_bytes > 0 && e.start_bytes.saturating_add(e.size_bytes) <= self.target.size_bytes => errors.extend(self.layout_errors(e.size_bytes)),
                    Some(_) => errors.push("the chosen free extent is empty or outside the target disk".into()),
                    None => errors.push("manual mode requires the chosen free space".into()),
                }
            }
        }
        if self.nvidia && !self.nvidia_license {
            errors.push("the NVIDIA driver license must be accepted".into());
        }
        for (name, value) in [("locale", &self.locale), ("keyboard", &self.keyboard), ("timezone", &self.timezone), ("full name", &self.full_name), ("username", &self.username), ("hostname", &self.hostname)] {
            if value.trim().is_empty() {
                errors.push(format!("{name} is required"));
            }
        }
        // These are written into files the installed system reads back and into
        // chpasswd's line: nothing may break out of its field.
        if !self.locale.is_empty() && !valid_locale(&self.locale) {
            errors.push("locale is not a valid locale name (e.g. en_US.UTF-8)".into());
        }
        if !self.keyboard.is_empty() && !valid_keyboard(&self.keyboard) {
            errors.push("keyboard is not a valid layout name (e.g. us, it)".into());
        }
        if !self.timezone.is_empty() && !valid_timezone(&self.timezone) {
            errors.push("timezone is not a valid zone name (e.g. Europe/Rome)".into());
        }
        if !self.full_name.is_empty() && !valid_full_name(&self.full_name) {
            errors.push("full name cannot contain ':' or control characters".into());
        }
        if self.password.chars().any(char::is_control) {
            errors.push("the account password cannot contain control characters".into());
        }
        if password_problem(&self.password).is_some() {
            errors.push("the account password needs 8 characters with a digit or a symbol".into());
        }
        if !self.username.is_empty() && (!valid_username(&self.username) || self.username == "root") {
            errors.push("username must start with a lowercase letter or '_', hold only a-z 0-9 _ -, and not be root".into());
        }
        if !self.hostname.is_empty() && !valid_hostname(&self.hostname) {
            errors.push("hostname must be 1-63 letters, digits, '-' or '.', starting and ending with a letter or digit".into());
        }
        errors
    }

    fn ref_errors(&self, p: &PartitionRef, label: &str) -> Vec<String> {
        let mut errors = Vec::new();
        if !p.path.starts_with("/dev/") {
            errors.push(format!("{label} path must be an absolute /dev/ path"));
        }
        if p.disk_path != self.target.path {
            errors.push(format!("{label} belongs to a different disk"));
        }
        if !p.disk_serial.is_empty() && p.disk_serial != self.target.serial {
            errors.push(format!("{label} disk serial does not match the target"));
        }
        if p.size_bytes == 0 {
            errors.push(format!("{label} size is missing"));
        }
        if p.partuuid.trim().is_empty() && p.uuid.trim().is_empty() {
            errors.push(format!("{label} has no stable PARTUUID or UUID"));
        }
        errors
    }

    fn layout_errors(&self, limit_bytes: u64) -> Vec<String> {
        let mut errors = Vec::new();
        let count = |role| self.partitions.iter().filter(|p| p.role == role).count();
        for p in &self.partitions {
            match p.role {
                Role::Root if p.size_bytes < MIN_ROOT_BYTES => errors.push("root partition must be at least 20 GiB".into()),
                Role::Esp if !(ESP_MIN_BYTES..=ESP_MAX_BYTES).contains(&p.size_bytes) => errors.push("EFI system partition must be 512 MiB to 1 GiB".into()),
                _ if p.size_bytes == 0 => errors.push(format!("{} partition has no size", p.role.name())),
                _ => {}
            }
        }
        if count(Role::Root) != 1 || count(Role::Esp) != 1 {
            errors.push("the layout must contain exactly one root and one EFI system partition".into());
        }
        if count(Role::Home) > 1 || count(Role::Swap) > 1 {
            errors.push("the layout can contain at most one home and one swap partition".into());
        }
        if self.partitions.iter().fold(0u64, |a, p| a.saturating_add(p.size_bytes)) > limit_bytes {
            errors.push("the planned partitions exceed the available space".into());
        }
        errors
    }
}

/// `en_US.UTF-8`, `sr_RS@latin`.
pub fn valid_locale(value: &str) -> bool {
    !value.is_empty() && value.len() <= 64 && value.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '@' | '-'))
}

/// An XKB layout name, possibly a comma separated list.
pub fn valid_keyboard(value: &str) -> bool {
    !value.is_empty() && value.len() <= 64 && value.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ','))
}

/// A zoneinfo name: never `.`, `..` or an absolute path.
pub fn valid_timezone(value: &str) -> bool {
    value.len() <= 64 && value.split('/').all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '+')))
}

pub fn valid_full_name(value: &str) -> bool {
    !value.trim().is_empty() && !value.chars().any(|c| c.is_control() || c == ':')
}

pub fn valid_username(value: &str) -> bool {
    let mut chars = value.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && value.len() <= 32
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

pub fn valid_hostname(value: &str) -> bool {
    let edge = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric());
    value.len() <= 63 && edge(value.chars().next()) && edge(value.chars().last()) && value.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
}

/// `short` or `weak` (letters only); `None` when the password will do.
pub fn password_problem(value: &str) -> Option<&'static str> {
    if value.chars().count() < 8 {
        Some("short")
    } else if value.chars().all(|c| c.is_ascii_alphabetic()) {
        Some("weak")
    } else {
        None
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ProbeResponse {
    pub disks: Vec<DiskInfo>,
    pub hardware: HardwareInfo,
}

/// The lists the live system offers.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SystemOptions {
    pub locales: Vec<String>,
    pub keyboards: Vec<String>,
    pub timezones: Vec<String>,
    pub default_locale: String,
    pub default_keyboard: String,
    pub default_timezone: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ValidationResult {
    pub ok: bool,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct JobStatus {
    pub stage: String,
    pub progress: u8,
    pub done: bool,
    pub success: bool,
    pub error: Option<String>,
    /// The system is installed, but not NVIDIA's driver.
    pub no_driver: bool,
    pub log: Vec<String>,
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn plan() -> InstallPlan {
        InstallPlan {
            target: TargetDisk { path: "/dev/nvme0n1".into(), serial: "S1".into(), model: "Disk".into(), size_bytes: 100 * GIB },
            partitions: vec![PartitionSpec { role: Role::Esp, size_bytes: 512 * MIB }, PartitionSpec { role: Role::Root, size_bytes: 20 * GIB }],
            profile: PROFILE_GENERIC.into(),
            locale: "en_US.UTF-8".into(),
            keyboard: "us".into(),
            timezone: "Europe/Rome".into(),
            full_name: "Ada Lovelace".into(),
            username: "ada".into(),
            password: "correct-horse".into(),
            hostname: "ada-lite".into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_good_plan_has_no_errors() {
        assert_eq!(plan().basic_errors(), Vec::<String>::new());
    }

    #[test]
    fn account_and_system_names_cannot_break_out() {
        assert!(valid_hostname("lite.local") && !valid_hostname("-x") && !valid_hostname("a_b") && !valid_hostname(""));
        assert!(valid_username("_svc-1") && !valid_username("Anna") && !valid_username("1a"));
        assert!(!valid_locale("en_US\nLC_ALL=x") && !valid_keyboard("us\"; rm -rf /"));
        for bad in ["../../etc/shadow", "/etc/passwd", "Europe//Rome", "Europe/..", ""] {
            assert!(!valid_timezone(bad), "{bad}");
        }
        let mut p = plan();
        p.password = "abc\nroot:x".into();
        p.username = "root".into();
        p.full_name = "a:b".into();
        assert_eq!(p.basic_errors().len(), 3);
    }

    #[test]
    fn each_mode_keeps_to_its_own_fields() {
        let mut p = plan();
        p.free_extent = Some(FreeExtent { start_bytes: 0, size_bytes: 40 * GIB });
        assert!(p.basic_errors().iter().any(|e| e.contains("erase mode cannot")));
        p.mode = Mode::Manual;
        assert!(p.basic_errors().is_empty());
        p.free_extent = Some(FreeExtent { start_bytes: 95 * GIB, size_bytes: 40 * GIB });
        assert!(!p.basic_errors().is_empty());
        p.mode = Mode::Existing;
        assert!(!p.basic_errors().is_empty());
    }

    #[test]
    fn a_vfat_data_partition_is_not_the_startup_partition() {
        let part = |path: &str, flags: &[&str]| DiskInfo { path: path.into(), fstype: "vfat".into(), partflags: flags.iter().map(|s| s.to_string()).collect(), ..Default::default() };
        let disk = DiskInfo { children: vec![part("/dev/sda1", &[]), part("/dev/sda2", &["esp"])], ..Default::default() };
        assert_eq!(disk.usable_esp().unwrap().path, "/dev/sda2");
    }

    #[test]
    fn a_disk_held_as_a_whole_is_busy() {
        let d = DiskInfo { serial: "S".into(), size_bytes: 100 * GIB, holders: vec!["dm-0".into()], pttype: "gpt".into(), ..Default::default() };
        assert_eq!(d.reasons(Mode::Erase, None), vec![Reason::Busy]);
    }

    #[test]
    fn a_disk_with_an_old_table_can_be_erased_but_not_shared() {
        let d = DiskInfo { serial: "S".into(), size_bytes: 100 * GIB, pttype: "dos".into(), ..Default::default() };
        assert!(d.reasons(Mode::Erase, None).is_empty());
        assert_eq!(d.reasons(Mode::Manual, None), vec![Reason::Table]);
        assert_eq!(d.reasons(Mode::Existing, None), vec![Reason::Table]);
    }
}
