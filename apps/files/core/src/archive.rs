//! Archives: list, extract and create `.zip`, `.tar` and `.tar.gz` / `.tgz`.
//!
//! Everything here is blocking `std::fs` work; callers run it through
//! `tokio::task::spawn_blocking` (see [`run`]). Paths handed in are already
//! resolved inside the user's home (or a mounted drive) by `fs_util::resolve`.
//!
//! Guards:
//!
//! - **Zip slip**: every entry name is cleaned by [`safe_entry_path`]; an
//!   absolute name, a `..` component, a drive prefix or a NUL rejects the
//!   whole archive. Extraction goes into a folder this module creates fresh,
//!   and symlinks / hard links / device entries are skipped (counted in
//!   `skipped`), so no entry can redirect a later write outside it.
//! - **Huge archives and bombs**: at most [`MAX_ENTRIES`] entries and
//!   [`MAX_UNPACKED`] bytes. The declared sizes are checked before anything is
//!   written, a declared ratio over [`MAX_RATIO`] on a large archive is
//!   refused, and the bytes actually written are counted as well, so a header
//!   that lies cannot push past the limit. A failed extraction removes the
//!   folder it created.
//! - Creating an archive skips symlinks (never follows them) and stops at the
//!   same entry and size limits.
//!
//! `.tar.xz` and `.7z` are not supported: no pure-Rust decoder is in the
//! dependency tree.

use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Component, Path, PathBuf};

use serde::Serialize;
use lite_compat::errors::AppError;

/// Most entries an archive may hold (listing, extracting or creating).
pub const MAX_ENTRIES: usize = 100_000;
/// Most bytes an archive may unpack to, or a new archive may take in.
pub const MAX_UNPACKED: u64 = 8 * 1024 * 1024 * 1024;
/// Largest unpacked / packed ratio accepted once an archive unpacks past
/// [`RATIO_FLOOR`] (ordinary text compresses about 10:1; bombs go far beyond).
pub const MAX_RATIO: u64 = 200;
pub const RATIO_FLOOR: u64 = 256 * 1024 * 1024;
/// Most entries one listing returns (the totals still count every entry).
pub const LIST_LIMIT: usize = 5_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Format {
    Zip,
    Tar,
    TarGz,
}

impl Format {
    /// The format a file name says, if it is one this module reads.
    pub fn from_name(name: &str) -> Option<Format> {
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".zip") {
            Some(Format::Zip)
        } else if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
            Some(Format::TarGz)
        } else if lower.ends_with(".tar") {
            Some(Format::Tar)
        } else {
            None
        }
    }

    /// A format the caller asked for by name (`zip`, `tar`, `tar.gz`, `tgz`).
    pub fn parse(name: &str) -> Option<Format> {
        match name.trim().trim_start_matches('.').to_ascii_lowercase().as_str() {
            "zip" | "" => Some(Format::Zip),
            "tar" => Some(Format::Tar),
            "tar.gz" | "tgz" | "targz" | "tar-gz" | "gz" | "gzip" => Some(Format::TarGz),
            _ => None,
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Format::Zip => "zip",
            Format::Tar => "tar",
            Format::TarGz => "tar.gz",
        }
    }

    /// The file name without this format's extension.
    pub fn stem(self, name: &str) -> String {
        let lower = name.to_ascii_lowercase();
        let cut = [".tar.gz", ".tgz", ".zip", ".tar"]
            .iter()
            .find(|ext| lower.ends_with(*ext))
            .map(|ext| name.len() - ext.len())
            .unwrap_or(name.len());
        let stem = name[..cut].trim();
        if stem.is_empty() { "archive".into() } else { stem.to_string() }
    }
}

/// Whether a name looks like an archive this module cannot open, for a
/// clearer error than "not an archive".
pub fn unsupported_archive(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [".tar.xz", ".txz", ".7z", ".rar", ".tar.bz2", ".tbz2", ".tar.zst"].iter().any(|e| lower.ends_with(e))
}

/// One entry of a listing.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Entry {
    /// Cleaned path inside the archive, `/`-separated, no trailing slash.
    pub path: String,
    pub dir: bool,
    pub size: u64,
    /// Unix seconds, when the archive records it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified: Option<i64>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Listing {
    pub format: Format,
    pub entries: Vec<Entry>,
    /// Every entry, also those past [`LIST_LIMIT`].
    pub total_entries: usize,
    pub total_size: u64,
    pub truncated: bool,
}

/// The result of an extraction.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Extracted {
    /// The folder the entries went into.
    pub dest: PathBuf,
    pub files: usize,
    pub dirs: usize,
    pub bytes: u64,
    /// Links and special entries that were not created.
    pub skipped: usize,
}

/// The result of creating an archive.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Created {
    pub path: PathBuf,
    pub files: usize,
    pub dirs: usize,
    /// Bytes taken in (before compression).
    pub bytes: u64,
    /// Size of the archive written.
    pub size: u64,
    pub skipped: usize,
}

fn bad(msg: impl Into<String>) -> AppError {
    AppError::BadRequest(msg.into())
}

fn io_err(e: io::Error) -> AppError {
    AppError::Internal(format!("archive error: {e}"))
}

/// Run blocking archive work off the async runtime.
pub async fn run<T, F>(f: F) -> Result<T, AppError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, AppError> + Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| AppError::Internal(format!("archive task failed: {e}")))?
}

/// Clean an entry name into a relative path, or refuse it (zip slip).
///
/// Backslashes count as separators (archives made on Windows). Empty and `.`
/// components drop out; a name that is only those yields `Ok(None)` (the
/// archive's root, skipped).
pub fn safe_entry_path(name: &str) -> Result<Option<PathBuf>, AppError> {
    if name.contains('\0') {
        return Err(bad("the archive has an entry name with a NUL byte"));
    }
    let unified = name.replace('\\', "/");
    if unified.starts_with('/') || (unified.len() >= 2 && unified.as_bytes()[1] == b':') {
        return Err(bad(format!("the archive has an absolute entry path: {name}")));
    }
    let mut out = PathBuf::new();
    for comp in Path::new(&unified).components() {
        match comp {
            Component::Normal(seg) => out.push(seg),
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(bad(format!("the archive has an entry that leaves its folder: {name}")))
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(bad(format!("the archive has an absolute entry path: {name}")))
            }
        }
    }
    Ok(if out.as_os_str().is_empty() { None } else { Some(out) })
}

fn display(path: &Path) -> String {
    path.components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn check_totals(entries: usize, unpacked: u64, packed: u64) -> Result<(), AppError> {
    if entries > MAX_ENTRIES {
        return Err(bad(format!("the archive has more than {MAX_ENTRIES} entries")));
    }
    if unpacked > MAX_UNPACKED {
        return Err(bad(format!(
            "the archive unpacks to more than {} GB",
            MAX_UNPACKED / 1024 / 1024 / 1024
        )));
    }
    if unpacked > RATIO_FLOOR && unpacked / packed.max(1) > MAX_RATIO {
        return Err(bad("the archive expands far more than real files do (a zip bomb?)"));
    }
    Ok(())
}

/* ── Reading ──────────────────────────────────────────────────── */

const S_IFMT: u32 = 0o170000;
const S_IFLNK: u32 = 0o120000;
const S_IFREG: u32 = 0o100000;
const S_IFDIR: u32 = 0o040000;

/// What one archive entry is, once its name is known to be safe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    File,
    Dir,
    /// Links, devices, FIFOs: listed, never created.
    Other,
}

fn zip_kind(file: &zip::read::ZipFile<'_>) -> Kind {
    if file.is_dir() {
        return Kind::Dir;
    }
    match file.unix_mode().map(|m| m & S_IFMT) {
        Some(S_IFLNK) => Kind::Other,
        Some(0) | Some(S_IFREG) | None => Kind::File,
        Some(S_IFDIR) => Kind::Dir,
        Some(_) => Kind::Other,
    }
}

fn tar_kind(t: tar::EntryType) -> Kind {
    if t.is_dir() {
        Kind::Dir
    } else if t.is_file() || t == tar::EntryType::Continuous || t == tar::EntryType::GNUSparse {
        Kind::File
    } else {
        Kind::Other
    }
}

fn zip_time(file: &zip::read::ZipFile<'_>) -> Option<i64> {
    let t = file.last_modified();
    // Days from 1970-01-01 to the given civil date (Howard Hinnant's algorithm).
    let (y, m, d) = (t.year() as i64, t.month() as i64, t.day() as i64);
    if !(1..=12).contains(&m) || d < 1 {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + t.hour() as i64 * 3600 + t.minute() as i64 * 60 + t.second() as i64)
}

fn open_tar(path: &Path, format: Format) -> Result<tar::Archive<Box<dyn Read>>, AppError> {
    let file = BufReader::new(File::open(path).map_err(io_err)?);
    let reader: Box<dyn Read> = match format {
        Format::TarGz => Box::new(flate2::read::GzDecoder::new(file)),
        _ => Box::new(file),
    };
    Ok(tar::Archive::new(reader))
}

fn format_of(path: &Path) -> Result<Format, AppError> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if let Some(f) = Format::from_name(&name) {
        return Ok(f);
    }
    if unsupported_archive(&name) {
        return Err(bad("this archive type is not supported (zip, tar and tar.gz are)"));
    }
    Err(bad("not an archive (zip, tar or tar.gz)"))
}

/// List an archive's contents (read-only). Folders that only appear inside
/// entry paths are added, so the listing can be browsed as a tree.
pub fn list(path: &Path) -> Result<Listing, AppError> {
    let format = format_of(path)?;
    let mut entries: Vec<Entry> = Vec::new();
    let mut total_entries = 0usize;
    let mut total_size = 0u64;
    let mut push = |rel: PathBuf, kind: Kind, size: u64, modified: Option<i64>| {
        total_entries += 1;
        total_size = total_size.saturating_add(size);
        if entries.len() < LIST_LIMIT {
            entries.push(Entry { path: display(&rel), dir: kind == Kind::Dir, size, modified });
        }
    };
    match format {
        Format::Zip => {
            let mut zip = zip::ZipArchive::new(BufReader::new(File::open(path).map_err(io_err)?))
                .map_err(|e| bad(format!("unreadable zip: {e}")))?;
            if zip.len() > MAX_ENTRIES {
                return Err(bad(format!("the archive has more than {MAX_ENTRIES} entries")));
            }
            for i in 0..zip.len() {
                let file = zip.by_index_raw(i).map_err(|e| bad(format!("unreadable zip: {e}")))?;
                let Some(rel) = safe_entry_path(file.name())? else { continue };
                let kind = zip_kind(&file);
                let modified = zip_time(&file);
                push(rel, kind, if kind == Kind::File { file.size() } else { 0 }, modified);
            }
        }
        Format::Tar | Format::TarGz => {
            let mut archive = open_tar(path, format)?;
            let mut seen = 0usize;
            for entry in archive.entries().map_err(|e| bad(format!("unreadable tar: {e}")))? {
                let entry = entry.map_err(|e| bad(format!("unreadable tar: {e}")))?;
                let name = entry.path_bytes();
                let Some(rel) = safe_entry_path(&String::from_utf8_lossy(&name))? else { continue };
                let header = entry.header();
                let kind = tar_kind(header.entry_type());
                let size = if kind == Kind::File { header.size().unwrap_or(0) } else { 0 };
                let modified = header.mtime().ok().map(|m| m as i64);
                seen += 1;
                push(rel, kind, size, modified);
                if seen > MAX_ENTRIES {
                    return Err(bad(format!("the archive has more than {MAX_ENTRIES} entries")));
                }
            }
        }
    }
    let truncated = total_entries > entries.len();
    // Implied folders (entries like `a/b/c.txt` without an `a/` entry).
    let mut known: std::collections::HashSet<String> = entries.iter().filter(|e| e.dir).map(|e| e.path.clone()).collect();
    let mut implied = Vec::new();
    for e in &entries {
        let mut p = e.path.as_str();
        while let Some((parent, _)) = p.rsplit_once('/') {
            if known.insert(parent.to_string()) {
                implied.push(Entry { path: parent.to_string(), dir: true, size: 0, modified: None });
            }
            p = parent;
        }
    }
    entries.extend(implied);
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(Listing { format, entries, total_entries, total_size, truncated })
}

/* ── Extracting ───────────────────────────────────────────────── */

/// A free name for `name` inside `dir` (`name`, `name 2`, `name 3`, …).
pub fn free_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if fs::symlink_metadata(&first).is_err() {
        return first;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && !e.is_empty() && !name.ends_with(".tar.gz") => (s.to_string(), format!(".{e}")),
        _ if name.ends_with(".tar.gz") && name.len() > 7 => (name[..name.len() - 7].to_string(), ".tar.gz".to_string()),
        _ => (name.to_string(), String::new()),
    };
    for n in 2..100_000u32 {
        let candidate = dir.join(format!("{stem} {n}{ext}"));
        if fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    dir.join(format!("{stem} {}{ext}", std::process::id()))
}

/// The one folder every entry sits in, when there is exactly one.
fn single_root(listing: &Listing) -> Option<String> {
    let mut root: Option<&str> = None;
    let mut has_nested = false;
    for e in &listing.entries {
        let (first, rest) = match e.path.split_once('/') {
            Some((f, r)) => (f, Some(r)),
            None => (e.path.as_str(), None),
        };
        if rest.is_none() && !e.dir {
            return None; // a file at the top
        }
        if rest.is_some() {
            has_nested = true;
        }
        match root {
            None => root = Some(first),
            Some(r) if r == first => {}
            Some(_) => return None,
        }
    }
    if has_nested { root.map(str::to_string) } else { None }
}

struct Writer<'a> {
    dest: &'a Path,
    strip: Option<&'a str>,
    written: u64,
    out: Extracted,
}

impl Writer<'_> {
    /// Where an entry goes, after dropping the single root folder.
    fn target(&self, rel: &Path) -> Option<PathBuf> {
        let rel = match self.strip {
            Some(root) => rel.strip_prefix(root).ok()?.to_path_buf(),
            None => rel.to_path_buf(),
        };
        if rel.as_os_str().is_empty() {
            None
        } else {
            Some(self.dest.join(rel))
        }
    }

    fn dir(&mut self, rel: &Path) -> Result<(), AppError> {
        if let Some(target) = self.target(rel) {
            fs::create_dir_all(&target).map_err(io_err)?;
            self.out.dirs += 1;
        }
        Ok(())
    }

    fn file(&mut self, rel: &Path, reader: &mut dyn Read, declared: u64) -> Result<(), AppError> {
        let Some(target) = self.target(rel) else { return Ok(()) };
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(io_err)?;
        }
        // A fresh folder holds no links, but stay strict: never write
        // through one.
        if fs::symlink_metadata(&target).map(|m| m.file_type().is_symlink()).unwrap_or(false) {
            self.out.skipped += 1;
            return Ok(());
        }
        let mut file = BufWriter::new(File::create(&target).map_err(io_err)?);
        // The entry may not exceed what it declared, nor the archive limit.
        let room = (MAX_UNPACKED - self.written).min(declared.saturating_add(1));
        let copied = io::copy(&mut reader.take(room), &mut file).map_err(io_err)?;
        if copied > declared || self.written + copied > MAX_UNPACKED {
            return Err(bad("an archive entry is larger than it says (a zip bomb?)"));
        }
        file.flush().map_err(io_err)?;
        self.written += copied;
        self.out.files += 1;
        self.out.bytes += copied;
        Ok(())
    }
}

/// Extract `archive` into a new folder inside `into` and return what was
/// written. The folder is named after the archive, or after its single root
/// folder when every entry sits in one; an existing name gets a number.
pub fn extract(archive: &Path, into: &Path) -> Result<Extracted, AppError> {
    let listing = list(archive)?;
    let format = listing.format;
    let packed = fs::metadata(archive).map_err(io_err)?.len();
    check_totals(listing.total_entries, listing.total_size, packed)?;
    if !fs::metadata(into).map(|m| m.is_dir()).unwrap_or(false) {
        return Err(AppError::NotFound("destination folder not found".into()));
    }
    let root = if listing.truncated { None } else { single_root(&listing) };
    let name = match &root {
        Some(r) => r.clone(),
        None => {
            let file = archive.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            format.stem(&file)
        }
    };
    let dest = free_path(into, &name);
    fs::create_dir(&dest).map_err(io_err)?;
    let mut w = Writer {
        dest: &dest,
        strip: root.as_deref(),
        written: 0,
        out: Extracted { dest: dest.clone(), files: 0, dirs: 0, bytes: 0, skipped: 0 },
    };
    let result = extract_into(archive, format, &mut w);
    match result {
        Ok(()) => Ok(w.out),
        Err(e) => {
            let _ = fs::remove_dir_all(&dest);
            Err(e)
        }
    }
}

fn extract_into(archive: &Path, format: Format, w: &mut Writer<'_>) -> Result<(), AppError> {
    match format {
        Format::Zip => {
            let mut zip = zip::ZipArchive::new(BufReader::new(File::open(archive).map_err(io_err)?))
                .map_err(|e| bad(format!("unreadable zip: {e}")))?;
            for i in 0..zip.len() {
                let mut file = zip.by_index(i).map_err(|e| bad(format!("unreadable zip entry: {e}")))?;
                let Some(rel) = safe_entry_path(file.name())? else { continue };
                match zip_kind(&file) {
                    Kind::Dir => w.dir(&rel)?,
                    Kind::File => {
                        let declared = file.size();
                        w.file(&rel, &mut file, declared)?;
                    }
                    Kind::Other => w.out.skipped += 1,
                }
            }
        }
        Format::Tar | Format::TarGz => {
            let mut tar = open_tar(archive, format)?;
            for entry in tar.entries().map_err(|e| bad(format!("unreadable tar: {e}")))? {
                let mut entry = entry.map_err(|e| bad(format!("unreadable tar: {e}")))?;
                let name = String::from_utf8_lossy(&entry.path_bytes()).into_owned();
                let Some(rel) = safe_entry_path(&name)? else { continue };
                let kind = tar_kind(entry.header().entry_type());
                match kind {
                    Kind::Dir => w.dir(&rel)?,
                    Kind::File => {
                        let declared = entry.header().size().unwrap_or(0);
                        w.file(&rel, &mut entry, declared)?;
                    }
                    Kind::Other => w.out.skipped += 1,
                }
            }
        }
    }
    Ok(())
}

/* ── Creating ─────────────────────────────────────────────────── */

/// One item to pack: `(path on disk, name in the archive, is_dir)`.
type Item = (PathBuf, String, bool);

/// Everything to pack, the bytes it holds and how many entries were skipped.
fn collect(sources: &[PathBuf]) -> Result<(Vec<Item>, u64, usize), AppError> {
    let mut items = Vec::new();
    let mut total = 0u64;
    let mut skipped = 0usize;
    let mut stack: Vec<(PathBuf, String)> = Vec::new();
    let mut seen_top = std::collections::HashSet::new();
    for src in sources {
        let name = src.file_name().map(|n| n.to_string_lossy().into_owned())
            .ok_or_else(|| bad("cannot archive the home folder itself"))?;
        if !seen_top.insert(name.clone()) {
            return Err(bad(format!("two selected items are both named {name}")));
        }
        stack.push((src.clone(), name));
    }
    // Depth-first, in a stable order.
    stack.reverse();
    while let Some((path, name)) = stack.pop() {
        let meta = fs::symlink_metadata(&path).map_err(io_err)?;
        let ft = meta.file_type();
        if ft.is_symlink() {
            skipped += 1;
            continue;
        }
        if ft.is_dir() {
            items.push((path.clone(), name.clone(), true));
            let mut children: Vec<_> = fs::read_dir(&path).map_err(io_err)?
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            children.sort();
            for child in children.into_iter().rev() {
                stack.push((path.join(&child), format!("{name}/{child}")));
            }
        } else if ft.is_file() {
            total = total.saturating_add(meta.len());
            items.push((path, name, false));
        } else {
            skipped += 1;
        }
        if items.len() > MAX_ENTRIES {
            return Err(bad(format!("more than {MAX_ENTRIES} files to archive")));
        }
        if total > MAX_UNPACKED {
            return Err(bad(format!("more than {} GB to archive", MAX_UNPACKED / 1024 / 1024 / 1024)));
        }
    }
    Ok((items, total, skipped))
}

/// Pack `sources` into a new archive at `dest` (which must not exist). The
/// archive holds each source under its own name. A failure removes the
/// partial file.
pub fn create(sources: &[PathBuf], dest: &Path, format: Format) -> Result<Created, AppError> {
    if sources.is_empty() {
        return Err(bad("nothing to archive"));
    }
    if fs::symlink_metadata(dest).is_ok() {
        return Err(bad("the archive file already exists"));
    }
    for src in sources {
        if dest.starts_with(src) {
            return Err(bad("the archive cannot be written inside a folder it packs"));
        }
    }
    let (items, total, skipped) = collect(sources)?;
    let result = write_archive(&items, dest, format);
    match result {
        Ok(()) => {
            let size = fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
            let dirs = items.iter().filter(|i| i.2).count();
            Ok(Created { path: dest.to_path_buf(), files: items.len() - dirs, dirs, bytes: total, size, skipped })
        }
        Err(e) => {
            let _ = fs::remove_file(dest);
            Err(e)
        }
    }
}

fn write_archive(items: &[Item], dest: &Path, format: Format) -> Result<(), AppError> {
    let out = BufWriter::new(File::create(dest).map_err(io_err)?);
    match format {
        Format::Zip => {
            let mut zip = zip::ZipWriter::new(out);
            for (path, name, is_dir) in items {
                let meta = fs::metadata(path).map_err(io_err)?;
                #[cfg(unix)]
                let mode = { use std::os::unix::fs::PermissionsExt; meta.permissions().mode() & 0o777 };
                #[cfg(not(unix))]
                let mode = if *is_dir { 0o755 } else { 0o644 };
                let opts = zip::write::FileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated)
                    .unix_permissions(mode)
                    .large_file(meta.len() >= u32::MAX as u64);
                if *is_dir {
                    zip.add_directory(format!("{name}/"), opts).map_err(|e| AppError::Internal(e.to_string()))?;
                } else {
                    zip.start_file(name.as_str(), opts).map_err(|e| AppError::Internal(e.to_string()))?;
                    let mut f = File::open(path).map_err(io_err)?;
                    io::copy(&mut f, &mut zip).map_err(io_err)?;
                }
            }
            zip.finish().map_err(|e| AppError::Internal(e.to_string()))?.flush().map_err(io_err)?;
        }
        Format::Tar | Format::TarGz => {
            let writer: Box<dyn Write> = match format {
                Format::TarGz => Box::new(flate2::write::GzEncoder::new(out, flate2::Compression::default())),
                _ => Box::new(out),
            };
            let mut tar = tar::Builder::new(writer);
            tar.follow_symlinks(false);
            for (path, name, is_dir) in items {
                if *is_dir {
                    tar.append_dir(name, path).map_err(io_err)?;
                } else {
                    let mut f = File::open(path).map_err(io_err)?;
                    tar.append_file(name, &mut f).map_err(io_err)?;
                }
            }
            let mut inner = tar.into_inner().map_err(io_err)?;
            inner.flush().map_err(io_err)?;
            // Dropping the GzEncoder writes the gzip trailer; do it here so an
            // error is not lost in a drop.
            drop(inner);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("shiny-files-archive-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn entry_paths_are_cleaned_or_refused() {
        assert_eq!(safe_entry_path("a/b.txt").unwrap(), Some(PathBuf::from("a/b.txt")));
        assert_eq!(safe_entry_path("./a//b/").unwrap(), Some(PathBuf::from("a/b")));
        assert_eq!(safe_entry_path("a\\b.txt").unwrap(), Some(PathBuf::from("a/b.txt")));
        assert_eq!(safe_entry_path("./").unwrap(), None);
        assert!(safe_entry_path("../evil").is_err());
        assert!(safe_entry_path("a/../../evil").is_err());
        assert!(safe_entry_path("/etc/passwd").is_err());
        assert!(safe_entry_path("C:\\x").is_err());
        assert!(safe_entry_path("..\\x").is_err());
        assert!(safe_entry_path("a\0b").is_err());
    }

    #[test]
    fn formats_and_stems() {
        assert_eq!(Format::from_name("x.ZIP"), Some(Format::Zip));
        assert_eq!(Format::from_name("x.tar.gz"), Some(Format::TarGz));
        assert_eq!(Format::from_name("x.tgz"), Some(Format::TarGz));
        assert_eq!(Format::from_name("x.tar"), Some(Format::Tar));
        assert_eq!(Format::from_name("x.7z"), None);
        assert!(unsupported_archive("x.tar.xz"));
        assert_eq!(Format::parse("tar.gz"), Some(Format::TarGz));
        assert_eq!(Format::parse("rar"), None);
        assert_eq!(Format::Zip.stem("Photos.zip"), "Photos");
        assert_eq!(Format::TarGz.stem("src.tar.gz"), "src");
        assert_eq!(Format::Zip.stem(".zip"), "archive");
    }

    #[test]
    fn totals_refuse_bombs_and_huge_archives() {
        assert!(check_totals(10, 1024, 512).is_ok());
        assert!(check_totals(MAX_ENTRIES + 1, 0, 1).is_err());
        assert!(check_totals(1, MAX_UNPACKED + 1, MAX_UNPACKED).is_err());
        assert!(check_totals(1, 1024 * 1024 * 1024, 1024).is_err());
    }

    fn fixture(root: &Path) -> PathBuf {
        let src = root.join("Project");
        fs::create_dir_all(src.join("docs/empty")).unwrap();
        fs::write(src.join("readme.txt"), "hello archive").unwrap();
        fs::write(src.join("docs/a.md"), "# A\n".repeat(100)).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc/passwd", src.join("link")).unwrap();
        src
    }

    #[test]
    fn round_trip_every_format() {
        for format in [Format::Zip, Format::Tar, Format::TarGz] {
            let root = tmp(format.extension());
            let src = fixture(&root);
            let dest = root.join(format!("Project.{}", format.extension()));
            let made = create(std::slice::from_ref(&src), &dest, format).unwrap();
            assert_eq!(made.files, 2, "{format:?}");
            assert_eq!(made.dirs, 3, "{format:?}");
            #[cfg(unix)]
            assert_eq!(made.skipped, 1);

            let listing = list(&dest).unwrap();
            let paths: Vec<_> = listing.entries.iter().map(|e| e.path.as_str()).collect();
            assert!(paths.contains(&"Project/readme.txt"), "{paths:?}");
            assert!(paths.contains(&"Project/docs/empty"), "{paths:?}");

            let out = root.join("out");
            fs::create_dir(&out).unwrap();
            let got = extract(&dest, &out).unwrap();
            // Single root folder: extracted as out/Project, not out/Project/Project.
            assert_eq!(got.dest, out.join("Project"));
            assert_eq!(fs::read_to_string(out.join("Project/readme.txt")).unwrap(), "hello archive");
            assert!(out.join("Project/docs/empty").is_dir());
            assert!(fs::symlink_metadata(out.join("Project/link")).is_err());
            // A second extraction gets a fresh folder.
            let again = extract(&dest, &out).unwrap();
            assert_eq!(again.dest, out.join("Project 2"));
            let _ = fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn loose_files_extract_into_a_named_folder() {
        let root = tmp("loose");
        fs::write(root.join("a.txt"), "a").unwrap();
        fs::write(root.join("b.txt"), "b").unwrap();
        let dest = root.join("pair.zip");
        create(&[root.join("a.txt"), root.join("b.txt")], &dest, Format::Zip).unwrap();
        let out = root.join("out");
        fs::create_dir(&out).unwrap();
        let got = extract(&dest, &out).unwrap();
        assert_eq!(got.dest, out.join("pair"));
        assert_eq!(fs::read_to_string(out.join("pair/b.txt")).unwrap(), "b");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn zip_slip_is_refused_and_leaves_nothing() {
        let root = tmp("slip");
        let dest = root.join("evil.zip");
        {
            let mut zip = zip::ZipWriter::new(File::create(&dest).unwrap());
            let opts = zip::write::FileOptions::default();
            zip.start_file("ok.txt", opts).unwrap();
            zip.write_all(b"fine").unwrap();
            zip.start_file("../escaped.txt", opts).unwrap();
            zip.write_all(b"bad").unwrap();
            zip.finish().unwrap();
        }
        let out = root.join("out");
        fs::create_dir(&out).unwrap();
        assert!(extract(&dest, &out).is_err());
        assert!(list(&dest).is_err());
        assert!(!root.join("escaped.txt").exists());
        assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn tar_slip_is_refused() {
        let root = tmp("tarslip");
        let dest = root.join("evil.tar");
        {
            // tar::Builder refuses `..` itself, so write the header by hand.
            let mut b = tar::Builder::new(File::create(&dest).unwrap());
            let mut h = tar::Header::new_gnu();
            let name = b"../escaped.txt";
            h.as_gnu_mut().unwrap().name[..name.len()].copy_from_slice(name);
            h.set_size(3);
            h.set_mode(0o644);
            h.set_entry_type(tar::EntryType::Regular);
            h.set_cksum();
            b.append(&h, &b"bad"[..]).unwrap();
            b.finish().unwrap();
        }
        let out = root.join("out");
        fs::create_dir(&out).unwrap();
        assert!(extract(&dest, &out).is_err());
        assert!(!root.join("escaped.txt").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_archive_cannot_pack_itself() {
        let root = tmp("self");
        let src = fixture(&root);
        assert!(create(std::slice::from_ref(&src), &src.join("me.zip"), Format::Zip).is_err());
        assert!(create(&[], &root.join("none.zip"), Format::Zip).is_err());
        let _ = fs::remove_dir_all(&root);
    }
}
