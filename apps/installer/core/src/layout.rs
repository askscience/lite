//! The disk as the window shows it, before and after (LiteAura's
//! `timeline-model.js`): spans, free spaces, the sizes of the new partitions and
//! what moving a boundary between them does.

use crate::plan::*;

pub const ESP_BYTES: u64 = 512 * MIB;
const PLACEMENT_GUARD: u64 = MIB;
const SWAP_PRESET: u64 = 8 * GIB;

/// What a person calls a partition.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Os {
    Windows,
    MacOs,
    Linux,
    Encrypted,
    Startup,
    Swap,
    Data,
    Empty,
    Other,
}

pub fn partition_os(part: &DiskInfo) -> Os {
    let fs = part.fstype.to_ascii_lowercase();
    let ty = part.parttypename.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| ty.contains(w));
    if part.partflags.iter().any(|f| f == "esp") || has(&["efi"]) {
        Os::Startup
    } else if part.is_swap() {
        Os::Swap
    } else if fs == "ntfs" || fs == "bitlocker" || has(&["microsoft", "windows", "bitlocker"]) {
        Os::Windows
    } else if fs == "apfs" || fs.starts_with("hfs") || has(&["apfs", "hfs", "apple"]) {
        Os::MacOs
    } else if fs == "crypto_luks" {
        Os::Encrypted
    } else if ["ext2", "ext3", "ext4", "btrfs", "xfs", "f2fs", "jfs"].contains(&fs.as_str()) || has(&["linux"]) {
        Os::Linux
    } else if ["exfat", "vfat", "fat32", "fat16"].contains(&fs.as_str()) {
        Os::Data
    } else if fs.is_empty() {
        Os::Empty
    } else {
        Os::Other
    }
}

/// The main system already on the disk (its largest one).
pub fn disk_os(disk: &DiskInfo) -> Option<Os> {
    disk.children.iter().filter(|p| matches!(partition_os(p), Os::Windows | Os::MacOs | Os::Linux)).max_by_key(|p| p.size_bytes).map(partition_os)
}

/// A free space and whether the system fits in it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Gap {
    pub extent: FreeExtent,
    pub usable: u64,
    pub fits: bool,
}

pub fn gaps(disk: &DiskInfo) -> Vec<Gap> {
    let mut out: Vec<Gap> = disk
        .free_extents
        .iter()
        .map(|e| {
            let start = e.start_bytes.min(disk.size_bytes);
            let size = e.size_bytes.min(disk.size_bytes - start);
            let usable = align(size.saturating_sub(PLACEMENT_GUARD));
            Gap { extent: FreeExtent { start_bytes: start, size_bytes: size }, usable, fits: usable >= ESP_BYTES + MIN_ROOT_BYTES }
        })
        .filter(|g| g.extent.size_bytes > 0)
        .collect();
    out.sort_by_key(|g| g.extent.start_bytes);
    out
}

pub fn largest_gap(disk: &DiskInfo) -> Option<Gap> {
    gaps(disk).into_iter().filter(|g| g.fits).max_by_key(|g| g.usable)
}

fn align(bytes: u64) -> u64 {
    bytes / MIB * MIB
}

/// The sizes the user chose. `root == 0`: all that is left.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Sizes {
    pub swap: u64,
    pub home: u64,
    pub root: u64,
}

impl Sizes {
    /// Room for the new partitions: a whole disk or one free space.
    pub fn usable(mode: Mode, disk: &DiskInfo, gap: Option<Gap>) -> u64 {
        match mode {
            Mode::Erase => align(disk.size_bytes.saturating_sub(MIB)),
            Mode::Manual => gap.map_or(0, |g| g.usable),
            Mode::Existing => 0,
        }
    }

    /// The default: startup, support memory (up to 8 GiB) and the system.
    pub fn recommended(usable: u64) -> Sizes {
        Sizes { swap: swap_preset(usable), home: 0, root: 0 }
    }

    /// The sizes held to what `usable` allows, the root getting the rest.
    pub fn fit(self, usable: u64) -> Sizes {
        let available = usable.saturating_sub(ESP_BYTES);
        let swap = align(self.swap.min(available.saturating_sub(MIN_ROOT_BYTES)));
        let home = if self.home == 0 { 0 } else { align(self.home.min((available - swap).saturating_sub(MIN_ROOT_BYTES))) };
        let rest = available - swap - home;
        let root = if self.root == 0 { rest } else { align(self.root.min(rest)) };
        Sizes { swap, home, root }
    }

    pub fn with_swap(self, on: bool, usable: u64) -> Sizes {
        let swap = if on { swap_preset(usable.saturating_sub(self.home)) } else { 0 };
        Sizes { swap, root: 0, ..self }
    }

    /// A separate partition for personal files: half of what is left.
    pub fn with_home(self, on: bool, usable: u64) -> Sizes {
        let after = usable.saturating_sub(ESP_BYTES + self.swap);
        let home = if on { align((after / 2).min(after.saturating_sub(MIN_ROOT_BYTES))) } else { 0 };
        Sizes { home, root: 0, ..self }
    }

    /// The new partitions in disk order; empty when the system does not fit.
    pub fn specs(self, usable: u64) -> Vec<PartitionSpec> {
        let s = self.fit(usable);
        if usable < ESP_BYTES + MIN_ROOT_BYTES || s.root < MIN_ROOT_BYTES {
            return Vec::new();
        }
        [(Role::Esp, ESP_BYTES), (Role::Swap, s.swap), (Role::Home, s.home), (Role::Root, s.root)]
            .into_iter()
            .filter(|p| p.1 > 0)
            .map(|(role, size_bytes)| PartitionSpec { role, size_bytes })
            .collect()
    }

    /// Moves the boundary that ends partition `left` by `delta` bytes, to whole
    /// GiB. The partition after it gives or takes the space.
    pub fn resize(self, usable: u64, left: Role, delta: i64) -> Sizes {
        let s = self.fit(usable);
        let moved = |v: u64| ((v as i64 + delta).max(0) as u64 + GIB / 2) / GIB * GIB;
        let available = usable.saturating_sub(ESP_BYTES);
        match left {
            Role::Swap => {
                let swap = moved(s.swap).min(available.saturating_sub(s.home + MIN_ROOT_BYTES));
                Sizes { swap, root: 0, ..s }.fit(usable)
            }
            Role::Home if s.home > 0 => {
                let home = moved(s.home).clamp(GIB, available.saturating_sub(s.swap + MIN_ROOT_BYTES).max(GIB));
                Sizes { home, root: 0, ..s }.fit(usable)
            }
            // The system's end: what it leaves stays free.
            Role::Root => {
                let rest = available.saturating_sub(s.swap + s.home);
                let root = moved(s.root).clamp(MIN_ROOT_BYTES, rest.max(MIN_ROOT_BYTES));
                Sizes { root: if root + MIB >= rest { 0 } else { root }, ..s }.fit(usable)
            }
            _ => s,
        }
    }
}

fn swap_preset(usable: u64) -> u64 {
    align(SWAP_PRESET.min(usable.saturating_sub(ESP_BYTES + MIN_ROOT_BYTES)))
}

/// What one part of a disk bar is.
#[derive(Clone, PartialEq, Debug)]
pub enum SpanKind {
    /// An existing partition that stays.
    Kept(usize),
    /// An existing partition that will be erased.
    Doomed(usize),
    /// The startup partition the new system reuses.
    Reused(usize),
    Free,
    New(Role),
}

#[derive(Clone, PartialEq, Debug)]
pub struct Span {
    pub kind: SpanKind,
    pub start: u64,
    pub size: u64,
}

/// The disk as it is.
pub fn now(disk: &DiskInfo) -> Vec<Span> {
    let offsets = disk.children.iter().all(|c| c.start_bytes > 0);
    let mut cursor = MIB;
    let mut out = Vec::new();
    for (i, c) in disk.children.iter().enumerate() {
        let start = if offsets { c.start_bytes } else { cursor };
        out.push(Span { kind: SpanKind::Kept(i), start, size: c.size_bytes });
        cursor = start + c.size_bytes;
    }
    if !disk.free_extents.is_empty() {
        out.extend(disk.free_extents.iter().map(|e| Span { kind: SpanKind::Free, start: e.start_bytes, size: e.size_bytes }));
    } else if disk.size_bytes > cursor + MIB {
        out.push(Span { kind: SpanKind::Free, start: cursor, size: disk.size_bytes - cursor });
    }
    out.sort_by_key(|s| s.start);
    out
}

/// The disk after the install.
pub fn after(disk: &DiskInfo, mode: Mode, sizes: Sizes, gap: Option<Gap>, root: Option<&str>) -> Vec<Span> {
    let place = |mut start: u64, usable: u64| {
        sizes.specs(usable).into_iter().map(move |p| {
            let s = Span { kind: SpanKind::New(p.role), start, size: p.size_bytes };
            start += p.size_bytes;
            s
        })
    };
    match mode {
        Mode::Erase => place(MIB, Sizes::usable(mode, disk, None)).collect(),
        Mode::Manual => {
            let mut out = now(disk);
            let Some(g) = gap else { return out };
            let new: Vec<Span> = place(g.extent.start_bytes, g.usable).collect();
            if new.is_empty() {
                return out;
            }
            out.retain(|s| !(s.kind == SpanKind::Free && s.start == g.extent.start_bytes));
            let end = new.last().map_or(g.extent.start_bytes, |s| s.start + s.size);
            let left = (g.extent.start_bytes + g.extent.size_bytes).saturating_sub(end);
            out.extend(new);
            // Less is the guard kept at the end, not a space anyone can use.
            if left >= 2 * MIB {
                out.push(Span { kind: SpanKind::Free, start: end, size: left });
            }
            out.sort_by_key(|s| s.start);
            out
        }
        Mode::Existing => {
            let esp = disk.usable_esp().map(|e| e.path.as_str());
            let mut out = now(disk);
            for s in &mut out {
                let SpanKind::Kept(i) = s.kind else { continue };
                let path = disk.children[i].path.as_str();
                if Some(path) == root {
                    s.kind = SpanKind::Doomed(i);
                } else if root.is_some() && Some(path) == esp {
                    s.kind = SpanKind::Reused(i);
                }
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim;

    #[test]
    fn the_recommended_sizes_fill_the_room() {
        let usable = 100 * GIB;
        let s = Sizes::recommended(usable);
        assert_eq!(s.swap, 8 * GIB);
        let specs = s.specs(usable);
        assert_eq!(specs.iter().map(|p| p.size_bytes).sum::<u64>(), usable);
        assert_eq!(specs.iter().map(|p| p.role).collect::<Vec<_>>(), [Role::Esp, Role::Swap, Role::Root]);
        // A small room gives up the support memory before the system.
        assert_eq!(Sizes::recommended(ESP_BYTES + MIN_ROOT_BYTES).swap, 0);
        assert!(Sizes::recommended(10 * GIB).specs(10 * GIB).is_empty());
    }

    #[test]
    fn personal_files_and_boundaries_keep_the_system_large_enough() {
        let usable = 100 * GIB;
        let s = Sizes::recommended(usable).with_home(true, usable);
        assert!(s.home > 0 && s.fit(usable).root >= MIN_ROOT_BYTES);
        let bigger = s.resize(usable, Role::Home, 500 * GIB as i64).fit(usable);
        assert_eq!(bigger.root, MIN_ROOT_BYTES + (usable - ESP_BYTES - bigger.swap - bigger.home - MIN_ROOT_BYTES));
        assert!(bigger.root >= MIN_ROOT_BYTES);
        let shrunk = s.resize(usable, Role::Root, -(10 * GIB as i64));
        assert!(shrunk.root > 0 && shrunk.fit(usable).root < s.fit(usable).root);
        let swapless = s.resize(usable, Role::Swap, -(100 * GIB as i64));
        assert_eq!(swapless.swap, 0);
    }

    #[test]
    fn after_keeps_what_exists() {
        let pc = sim::machine("pc").unwrap();
        let disk = &pc.disks[0];
        let gap = largest_gap(disk).unwrap();
        let sizes = Sizes::recommended(gap.usable);
        let after = after(disk, Mode::Manual, sizes, Some(gap), None);
        assert_eq!(after.iter().filter(|s| matches!(s.kind, SpanKind::Kept(_))).count(), disk.children.len());
        assert!(after.iter().any(|s| s.kind == SpanKind::New(Role::Root)));
        let end = gap.extent.start_bytes + gap.extent.size_bytes;
        assert!(after.iter().filter(|s| matches!(s.kind, SpanKind::New(_))).all(|s| s.start >= gap.extent.start_bytes && s.start + s.size <= end));
    }

    #[test]
    fn systems_are_named() {
        let pc = sim::machine("pc").unwrap();
        assert_eq!(disk_os(&pc.disks[0]), Some(Os::Windows));
    }
}
