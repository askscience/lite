//! Why a game cannot use the graphics card, and what fixes it here.
//!
//! Everything is read from files under a root (`/`; a folder in the tests):
//! the cards and their kernel drivers ([`lite_hw::gpu`]), the render nodes in
//! `/dev/dri`, and the distribution in `/etc/os-release`. Nothing is run and
//! nothing is changed: the user gets the command to run.

use std::os::fd::AsRawFd;
use std::path::Path;

use lite_hw::{Gpu, Vendor};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// No graphics card on this computer (a virtual machine without one).
    NoCard,
    /// A card, and no kernel driver using it: its firmware is missing.
    NoDriver,
    /// The driver works, this user may not open it.
    NoAccess,
    /// The driver works, the libraries that draw with it are missing.
    NoLibraries,
    /// Everything is drawn by the processor.
    Software,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Advice {
    pub trouble: Trouble,
    /// The cards, for the text ("AMD Radeon ..."); empty when there are none.
    pub cards: String,
    /// What to run in a terminal, when a command fixes it.
    pub command: Option<String>,
}

/// The distributions whose package names are known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Family {
    Debian,
    Fedora,
    Alpine,
    Arch,
    Suse,
    Other,
}

fn family(root: &Path) -> Family {
    let text = std::fs::read_to_string(root.join("etc/os-release")).unwrap_or_default();
    let field = |name: &str| text.lines().find_map(|l| l.strip_prefix(name)).unwrap_or("").trim_matches('"').to_string();
    let ids = format!("{} {}", field("ID="), field("ID_LIKE="));
    for id in ids.split_whitespace() {
        return match id {
            "debian" | "ubuntu" => Family::Debian,
            "fedora" | "rhel" => Family::Fedora,
            "alpine" | "postmarketos" => Family::Alpine,
            "arch" => Family::Arch,
            "suse" | "opensuse" => Family::Suse,
            _ => continue,
        };
    }
    Family::Other
}

fn install(family: Family, packages: &str) -> Option<String> {
    let tool = match family {
        Family::Debian => "sudo apt install",
        Family::Fedora => "sudo dnf install",
        Family::Alpine => "doas apk add",
        Family::Arch => "sudo pacman -S",
        Family::Suse => "sudo zypper install",
        Family::Other => return None,
    };
    (!packages.is_empty()).then(|| format!("{tool} {packages}"))
}

/// The packages with the firmware the kernel's driver of `card` asks for.
fn firmware(family: Family, card: &Gpu) -> &'static str {
    match (family, card.vendor) {
        (Family::Debian, Vendor::Amd) => "firmware-amd-graphics",
        (Family::Debian, Vendor::Intel) => "firmware-intel-graphics",
        (Family::Debian, Vendor::Nvidia) => "firmware-nvidia-graphics",
        (Family::Fedora, Vendor::Amd) => "amd-gpu-firmware",
        (Family::Fedora, Vendor::Intel) => "intel-gpu-firmware",
        (Family::Fedora, Vendor::Nvidia) => "nvidia-gpu-firmware",
        (Family::Alpine, Vendor::Amd) => "linux-firmware-amdgpu",
        (Family::Alpine, Vendor::Intel) => "linux-firmware-i915 linux-firmware-xe",
        (Family::Alpine, Vendor::Nvidia) => "linux-firmware-nvidia",
        (Family::Arch, _) => "linux-firmware",
        (Family::Suse, _) => "kernel-firmware-all",
        _ => "",
    }
}

/// The packages that draw with `card`: Mesa's GL and Vulkan drivers, or the
/// vendor's own for NVIDIA's closed driver.
fn libraries(family: Family, card: &Gpu) -> &'static str {
    let closed = card.driver == "nvidia";
    match (family, card.vendor) {
        (Family::Debian, _) if closed => "nvidia-driver-libs",
        (Family::Debian, _) => "libegl1 libgl1-mesa-dri mesa-vulkan-drivers",
        // NVIDIA's own is not in Fedora's repositories, nor made for musl.
        (Family::Fedora | Family::Alpine, _) if closed => "",
        (Family::Fedora, _) => "mesa-dri-drivers mesa-vulkan-drivers",
        (Family::Alpine, Vendor::Amd) => "mesa-dri-gallium mesa-vulkan-ati",
        (Family::Alpine, Vendor::Intel) => "mesa-dri-gallium mesa-vulkan-intel",
        (Family::Alpine, Vendor::Nvidia) => "mesa-dri-gallium mesa-vulkan-nouveau",
        (Family::Alpine, _) => "mesa-dri-gallium",
        (Family::Arch, _) if closed => "nvidia-utils",
        (Family::Arch, Vendor::Amd) => "mesa vulkan-radeon",
        (Family::Arch, Vendor::Intel) => "mesa vulkan-intel",
        (Family::Arch, Vendor::Nvidia) => "mesa vulkan-nouveau",
        (Family::Arch, _) => "mesa",
        (Family::Suse, _) if closed => "",
        (Family::Suse, Vendor::Amd) => "Mesa-dri libvulkan_radeon",
        (Family::Suse, Vendor::Intel) => "Mesa-dri libvulkan_intel",
        (Family::Suse, _) => "Mesa-dri",
        (Family::Other, _) => "",
    }
}

/// The render nodes: how many, and whether this user can open one.
fn nodes(root: &Path) -> (usize, bool) {
    let Ok(dir) = std::fs::read_dir(root.join("dev/dri")) else { return (0, false) };
    let all: Vec<_> = dir.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("renderD")).map(|e| e.path()).collect();
    let open = all.iter().any(|p| std::fs::OpenOptions::new().read(true).write(true).open(p).is_ok_and(|f| f.as_raw_fd() >= 0));
    (all.len(), open)
}

/// The group that owns the render nodes, by name.
fn node_group(root: &Path) -> String {
    use std::os::unix::fs::MetadataExt;
    let gid = std::fs::read_dir(root.join("dev/dri"))
        .into_iter()
        .flatten()
        .flatten()
        .find(|e| e.file_name().to_string_lossy().starts_with("renderD"))
        .and_then(|e| e.metadata().ok())
        .map(|m| m.gid());
    let groups = std::fs::read_to_string(root.join("etc/group")).unwrap_or_default();
    groups
        .lines()
        .find_map(|l| {
            let mut f = l.split(':');
            let name = f.next()?;
            (f.nth(1)?.parse::<u32>().ok() == gid && gid != Some(0)).then(|| name.to_string())
        })
        .unwrap_or_else(|| "video".into())
}

/// Why the card is not used. `software`: the game started, drawn by the
/// processor.
pub fn look(software: bool) -> Advice {
    look_at(Path::new("/"), software)
}

fn look_at(root: &Path, software: bool) -> Advice {
    let family = family(root);
    let cards = lite_hw::gpu::probe(root, false);
    // One of an unknown maker has no name worth saying ("Other 0x1111").
    let names: Vec<&str> = cards.iter().filter(|c| c.vendor != Vendor::Other).map(|c| c.model.as_str()).collect();
    let (count, open) = nodes(root);
    let driven = cards.iter().find(|c| !c.driver.is_empty());
    let (trouble, command) = match (cards.first(), driven) {
        // A board's own graphics are on no PCI bus: the render node tells.
        (None, _) if count == 0 => (Trouble::NoCard, None),
        // The screen of a virtual machine, not a card that lacks its firmware.
        (Some(card), _) if count == 0 && card.vendor == Vendor::Other => (Trouble::NoCard, None),
        _ if count > 0 && !open => {
            let group = node_group(root);
            let add = if family == Family::Alpine { format!("doas adduser $USER {group}") } else { format!("sudo usermod -aG {group} $USER") };
            (Trouble::NoAccess, Some(add))
        }
        (Some(card), None) => (Trouble::NoDriver, install(family, firmware(family, card))),
        (_, Some(card)) => (Trouble::NoLibraries, install(family, libraries(family, card))),
        (None, None) => (Trouble::NoLibraries, install(family, if family == Family::Debian { "libegl1 libgl1-mesa-dri mesa-vulkan-drivers" } else { "" })),
    };
    // Drawn by the processor with a working card: the libraries are why, or
    // there is no card at all, and then there is nothing to install.
    let trouble = if software { Trouble::Software } else { trouble };
    Advice { trouble, cards: names.join(", "), command }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Pc(tempfile::TempDir);

    impl Pc {
        fn new(os: &str) -> Pc {
            let d = tempfile::tempdir().unwrap();
            fs::create_dir_all(d.path().join("etc")).unwrap();
            fs::write(d.path().join("etc/os-release"), os).unwrap();
            fs::create_dir_all(d.path().join("sys/bus/pci/devices")).unwrap();
            Pc(d)
        }

        fn card(self, vendor: &str, device: &str, driver: &str) -> Pc {
            let dev = self.0.path().join("sys/bus/pci/devices/0000:03:00.0");
            fs::create_dir_all(&dev).unwrap();
            fs::write(dev.join("class"), "0x030000\n").unwrap();
            fs::write(dev.join("vendor"), vendor).unwrap();
            fs::write(dev.join("device"), device).unwrap();
            if !driver.is_empty() {
                std::os::unix::fs::symlink(format!("/x/drivers/{driver}"), dev.join("driver")).unwrap();
            }
            self
        }

        fn node(self) -> Pc {
            let d = self.0.path().join("dev/dri");
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("renderD128"), "").unwrap();
            self
        }

        fn look(&self) -> Advice {
            look_at(self.0.path(), false)
        }
    }

    #[test]
    fn no_card() {
        assert_eq!(Pc::new("ID=debian\n").look().trouble, Trouble::NoCard);
        let vm = Pc::new("ID=debian\n").card("0x1234", "0x1111", "bochs-drm").look();
        assert_eq!((vm.trouble, vm.cards.as_str()), (Trouble::NoCard, ""));
    }

    #[test]
    fn a_card_without_its_firmware() {
        let a = Pc::new("ID=fedora\n").card("0x1002", "0x7340", "").look();
        assert_eq!((a.trouble, a.command.as_deref()), (Trouble::NoDriver, Some("sudo dnf install amd-gpu-firmware")));
        assert!(a.cards.contains("AMD"));
    }

    #[test]
    fn missing_libraries_by_distribution() {
        let command = |os: &str, vendor: &str, driver: &str| {
            let a = Pc::new(os).card(vendor, "0x1234", driver).node().look();
            assert_eq!(a.trouble, Trouble::NoLibraries);
            a.command
        };
        assert_eq!(command("ID=linuxmint\nID_LIKE=\"ubuntu debian\"\n", "0x8086", "i915").unwrap(), "sudo apt install libegl1 libgl1-mesa-dri mesa-vulkan-drivers");
        assert_eq!(command("ID=alpine\n", "0x1002", "amdgpu").unwrap(), "doas apk add mesa-dri-gallium mesa-vulkan-ati");
        assert_eq!(command("ID=arch\n", "0x10de", "nvidia").unwrap(), "sudo pacman -S nvidia-utils");
        assert_eq!(command("ID=nixos\n", "0x1002", "amdgpu"), None);
    }

    #[test]
    fn a_node_nobody_may_open() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let pc = Pc::new("ID=debian\n").card("0x1002", "0x7340", "amdgpu").node();
        let node = pc.0.path().join("dev/dri/renderD128");
        let gid = fs::metadata(&node).unwrap().gid();
        fs::write(pc.0.path().join("etc/group"), format!("root:x:0:\nrender:x:{gid}:\n")).unwrap();
        fs::set_permissions(&node, fs::Permissions::from_mode(0)).unwrap();
        if fs::OpenOptions::new().read(true).open(&node).is_ok() {
            return; // root opens everything
        }
        let a = pc.look();
        assert_eq!(a.trouble, Trouble::NoAccess);
        let want = if gid == 0 { "sudo usermod -aG video $USER" } else { "sudo usermod -aG render $USER" };
        assert_eq!(a.command.as_deref(), Some(want));
    }
}
