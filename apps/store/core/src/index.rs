//! The store's index: every app of every catalogue, merged by id, in one
//! language, kept on disk so opening the store reads one small file instead
//! of parsing megabytes of XML or YAML.
//!
//! Two files in the cache folder (`~/.cache/lite/store/`):
//!
//! - `index-<lang>.bin`: what lists and search need, one record per app
//!   (name, summary, package, icon file, categories, a search text);
//! - `details-<lang>.bin`: the rest (description, screenshots, releases),
//!   one JSON record per app read only when its page opens.
//!
//! The index records the fingerprint of its sources (paths, sizes, times);
//! when a catalogue changes it is rebuilt, on the caller's thread (the store
//! runs it on a worker).

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::appstream::{self, Component, IconKind, Kind, Lang};
use crate::sources::{self, Format, Source};

const MAGIC: &[u8; 4] = b"LSIX";
/// Raise when the record layout changes.
pub const VERSION: u32 = 3;

/// The store's sections and the freedesktop categories each takes.
pub const CATEGORIES: [(&str, &[&str]); 10] = [
    ("audio-video", &["AudioVideo", "Audio", "Video", "Music", "Player", "Recorder"]),
    ("development", &["Development", "IDE", "Debugger", "RevisionControl"]),
    ("education", &["Education", "Languages"]),
    ("games", &["Game", "ActionGame", "ArcadeGame", "BoardGame", "CardGame", "LogicGame", "Simulation", "StrategyGame"]),
    ("graphics", &["Graphics", "2DGraphics", "3DGraphics", "Photography", "RasterGraphics", "VectorGraphics", "Viewer"]),
    ("internet", &["Network", "WebBrowser", "Email", "Chat", "InstantMessaging", "FileTransfer", "News"]),
    ("office", &["Office", "WordProcessor", "Spreadsheet", "Presentation", "Calendar", "ContactManagement", "Finance"]),
    ("science", &["Science", "Math", "Astronomy", "Biology", "Chemistry", "Physics"]),
    ("system", &["System", "Settings", "Monitor", "PackageManager", "TerminalEmulator", "FileManager", "HardwareSettings"]),
    ("utilities", &["Utility", "Accessibility", "TextEditor", "Archiving", "Calculator", "Clock"]),
];

/// The category bits of a list of freedesktop categories.
pub fn category_bits(cats: &[String]) -> u16 {
    let mut bits = 0u16;
    for (i, (_, names)) in CATEGORIES.iter().enumerate() {
        if cats.iter().any(|c| names.contains(&c.as_str())) {
            bits |= 1 << i;
        }
    }
    bits
}

/// Lite's machine tiers by name, 0 when none is given.
pub fn tier_code(s: &str) -> u8 {
    match s.trim() {
        "minimal" => 1,
        "mid" => 2,
        "strong" => 3,
        "gpu" => 4,
        _ => 0,
    }
}

/// One app as lists and search need it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub id: String,
    pub pkgname: String,
    pub name: String,
    pub summary: String,
    pub kind: Kind,
    pub cats: u16,
    /// The icon: a file, an http(s) URL, or empty.
    pub icon: String,
    /// The icon library glyph of a Lite app (`apps/notes`).
    pub lite_icon: String,
    pub origin: String,
    /// The newest release the catalogue knows (may be empty).
    pub version: String,
    /// The lowest machine tier it runs on (see [`tier_code`]).
    pub tier: u8,
    /// Memory required and recommended, MiB.
    pub mem: u32,
    pub rec_mem: u32,
    pub shots: u8,
    pub launchable: String,
    /// Lower-case search text: name, package, keywords, summary, separated by
    /// `\u{1}`.
    pub hay: String,
    detail_at: u64,
    detail_len: u32,
}

impl Entry {
    pub fn is_lite(&self) -> bool {
        self.origin == "lite" || self.pkgname.starts_with("lite-")
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ShotRec {
    pub caption: String,
    pub url: String,
    pub thumb: String,
    pub w: u32,
    pub h: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ReleaseRec {
    pub version: String,
    pub ts: i64,
    pub notes: String,
}

/// The rest of an app, for its page.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Detail {
    pub description: String,
    pub developer: String,
    pub license: String,
    pub homepage: String,
    pub shots: Vec<ShotRec>,
    pub releases: Vec<ReleaseRec>,
    pub content: u8,
    pub categories: Vec<String>,
}

/// Packages most people have heard of, by the names the distributions give them: they
/// come first where the Store shows a few apps big.
const KNOWN: [&str; 44] = [
    "ardour", "audacity", "blender", "calibre", "chromium", "darktable", "digikam", "dolphin-emu", "element-desktop", "evince", "filezilla", "firefox", "firefox-esr", "foliate", "freecad", "gimp",
    "gnome-maps", "godot", "handbrake", "hydrogen", "inkscape", "kdenlive", "keepassxc", "kicad", "kodi", "krita", "libreoffice", "lmms", "minetest", "mpv", "mumble", "musescore", "obs-studio",
    "openttd", "qbittorrent", "rawtherapee", "scummvm", "shotcut", "stellarium", "supertux", "supertuxkart", "thunderbird", "transmission-gtk", "vlc",
];

#[derive(Debug, Default)]
pub struct Index {
    pub entries: Vec<Entry>,
    pub lang: String,
    pub fingerprint: u64,
    /// Whether a distribution catalogue was found (not only metainfo files
    /// and Lite's own catalogue).
    pub has_catalog: bool,
    details: PathBuf,
    by_pkg: HashMap<String, usize>,
    by_id: HashMap<String, usize>,
    /// What [`Index::lite`] found.
    own: std::sync::OnceLock<Vec<usize>>,
}

/// Ids compare without a `.desktop` suffix (older catalogues had it).
pub fn norm_id(id: &str) -> &str {
    id.strip_suffix(".desktop").unwrap_or(id)
}

fn keep(c: &Component) -> bool {
    match c.kind {
        Kind::Desktop | Kind::Console => !c.pkgname.is_empty(),
        Kind::Generic | Kind::Addon => c.is_lite() && !c.pkgname.is_empty(),
        _ => false,
    }
}

/// Reads every source into components (in source order, merged by id).
pub fn gather(sources: &[Source], lang: &Lang) -> (Vec<Component>, bool) {
    let mut out: Vec<Component> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut has_catalog = false;
    for s in sources {
        let Ok(r) = sources::open(&s.path) else { continue };
        let origin = match s.format {
            Format::Metainfo => "metainfo".to_string(),
            _ => s.path.file_name().map(|n| n.to_string_lossy().split('.').next().unwrap_or("").to_string()).unwrap_or_default(),
        };
        let mut add = |c: Component| {
            if !keep(&c) {
                return;
            }
            let key = norm_id(&c.id).to_string();
            match at.get(&key) {
                Some(&i) => out[i].absorb(c),
                None => {
                    at.insert(key, out.len());
                    out.push(c);
                }
            }
        };
        let r = match s.format {
            Format::Yaml => appstream::yaml::read(r, lang, &origin, &mut add),
            _ => appstream::xml::read(r, lang, &origin, &mut add),
        };
        if let Ok(n) = r {
            if s.format != Format::Metainfo && origin != "lite" && n > 0 {
                has_catalog = true;
            }
        }
    }
    (out, has_catalog)
}

fn resolve_icon(c: &Component, bases: &[PathBuf], root: &Path) -> String {
    let mut icons: Vec<&appstream::Icon> = c.icons.iter().collect();
    // Best first: cached and local files, then remote, then stock names.
    icons.sort_by_key(|i| {
        let k = match i.kind {
            IconKind::Cached | IconKind::Local => 0,
            IconKind::Remote => 1,
            IconKind::Stock => 2,
        };
        // Drawn up to 72 px, twice that on a HiDPI screen.
        let fit = if i.width >= 128 { i.width - 128 } else { 10_000 - i.width };
        (k, fit)
    });
    for i in icons {
        let found = match i.kind {
            IconKind::Cached => sources::cached_icon(bases, &c.origin, &i.value, i.width),
            IconKind::Local => Some(PathBuf::from(&i.value)).filter(|p| p.is_file()),
            IconKind::Remote => return c.media_url(&i.value),
            IconKind::Stock => sources::stock_icon(root, &i.value),
        };
        if let Some(p) = found {
            return p.to_string_lossy().into_owned();
        }
    }
    String::new()
}

struct W(Vec<u8>);

impl W {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn s(&mut self, v: &str) {
        self.u32(v.len() as u32);
        self.0.extend_from_slice(v.as_bytes());
    }
}

struct R<'a> {
    b: &'a [u8],
    pos: usize,
}

impl R<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let s = self.b.get(self.pos..self.pos.checked_add(n)?)?;
        self.pos += n;
        Some(s)
    }
    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|s| s[0])
    }
    fn u16(&mut self) -> Option<u16> {
        self.take(2).map(|s| u16::from_le_bytes([s[0], s[1]]))
    }
    fn u32(&mut self) -> Option<u32> {
        self.take(4).map(|s| u32::from_le_bytes(s.try_into().unwrap()))
    }
    fn u64(&mut self) -> Option<u64> {
        self.take(8).map(|s| u64::from_le_bytes(s.try_into().unwrap()))
    }
    fn s(&mut self) -> Option<String> {
        let n = self.u32()? as usize;
        let b = self.take(n)?;
        Some(String::from_utf8_lossy(b).into_owned())
    }
}

fn index_path(dir: &Path, lang: &Lang) -> PathBuf {
    dir.join(format!("index-{}.bin", lang.full.to_lowercase().replace(|c: char| !c.is_ascii_alphanumeric() && c != '_', "")))
}

fn details_path(dir: &Path, lang: &Lang) -> PathBuf {
    dir.join(format!("details-{}.bin", lang.full.to_lowercase().replace(|c: char| !c.is_ascii_alphanumeric() && c != '_', "")))
}

/// How a build went, for the logs and the performance notes.
#[derive(Clone, Debug, Default)]
pub struct BuildStats {
    pub sources: usize,
    pub components: usize,
    pub millis: u128,
    pub rebuilt: bool,
}

impl Index {
    /// The index for `sources` from `dir`, rebuilt when its sources changed.
    /// `root` is where icons are looked up (`/`).
    pub fn open(sources: &[Source], root: &Path, dir: &Path, lang: &Lang) -> (Index, BuildStats) {
        let t = Instant::now();
        let fp = sources::fingerprint(sources, &[]) ^ (VERSION as u64);
        if let Some(ix) = Index::load(dir, lang, fp) {
            let n = ix.entries.len();
            return (ix, BuildStats { sources: sources.len(), components: n, millis: t.elapsed().as_millis(), rebuilt: false });
        }
        let ix = Index::build(sources, root, dir, lang, fp);
        let n = ix.entries.len();
        (ix, BuildStats { sources: sources.len(), components: n, millis: t.elapsed().as_millis(), rebuilt: true })
    }

    /// Parses every source and writes the two files (best effort: a cache that
    /// cannot be written is only slower next time).
    pub fn build(sources: &[Source], root: &Path, dir: &Path, lang: &Lang, fingerprint: u64) -> Index {
        let (comps, has_catalog) = gather(sources, lang);
        let mut bases: Vec<PathBuf> = sources::BASES.iter().map(|b| root.join(b)).collect();
        for s in sources {
            if !s.base.as_os_str().is_empty() && !bases.contains(&s.base) {
                bases.push(s.base.clone());
            }
        }
        let mut details = Vec::new();
        let mut entries = Vec::with_capacity(comps.len());
        for c in comps {
            let d = Detail {
                description: c.description.clone(),
                developer: c.developer.clone(),
                license: c.license.clone(),
                homepage: c.homepage.clone(),
                shots: c
                    .screenshots
                    .iter()
                    .take(8)
                    .map(|s| ShotRec { caption: s.caption.clone(), url: c.media_url(&s.url), thumb: if s.thumb.is_empty() { String::new() } else { c.media_url(&s.thumb) }, w: s.width, h: s.height })
                    .collect(),
                releases: {
                    let mut r: Vec<ReleaseRec> = c.releases.iter().map(|r| ReleaseRec { version: r.version.clone(), ts: r.timestamp, notes: r.notes.clone() }).collect();
                    r.sort_by(|a, b| b.ts.cmp(&a.ts).then_with(|| appstream::version_cmp(&b.version, &a.version)));
                    r.truncate(4);
                    r
                },
                content: c.content,
                categories: c.categories.clone(),
            };
            let json = serde_json::to_vec(&d).unwrap_or_default();
            let at = details.len() as u64;
            details.extend_from_slice(&json);
            let hay = format!("{}\u{1}{}\u{1}{}\u{1}{}", c.name, c.pkgname, c.keywords.join(" "), c.summary).to_lowercase();
            entries.push(Entry {
                icon: resolve_icon(&c, &bases, root),
                version: c.latest().map(|r| r.version.clone()).unwrap_or_default(),
                cats: category_bits(&c.categories),
                tier: tier_code(&c.lite_tier),
                shots: c.screenshots.len().min(255) as u8,
                id: c.id,
                pkgname: c.pkgname,
                name: c.name,
                summary: c.summary,
                kind: c.kind,
                lite_icon: c.lite_icon,
                origin: c.origin,
                mem: c.requires_memory,
                rec_mem: c.recommends_memory,
                launchable: c.launchable,
                hay,
                detail_at: at,
                detail_len: json.len() as u32,
            });
        }
        let mut ix = Index { entries, lang: lang.full.clone(), fingerprint, has_catalog, details: details_path(dir, lang), ..Default::default() };
        ix.make_maps();
        let _ = std::fs::create_dir_all(dir);
        let dpath = details_path(dir, lang);
        let tmp = dpath.with_extension("part");
        if std::fs::write(&tmp, &details).and_then(|_| std::fs::rename(&tmp, &dpath)).is_ok() {
            let _ = ix.save(dir, lang);
        } else {
            // Without the details file the pages come from memory: keep it
            // next to nothing else (tests, a read-only cache).
            ix.details = PathBuf::new();
        }
        ix
    }

    fn make_maps(&mut self) {
        self.by_pkg.clear();
        self.by_id.clear();
        for (i, e) in self.entries.iter().enumerate() {
            self.by_pkg.entry(e.pkgname.clone()).or_insert(i);
            self.by_id.insert(norm_id(&e.id).to_string(), i);
        }
    }

    fn save(&self, dir: &Path, lang: &Lang) -> std::io::Result<()> {
        let mut w = W(Vec::with_capacity(self.entries.len() * 200));
        w.0.extend_from_slice(MAGIC);
        w.u32(VERSION);
        w.u64(self.fingerprint);
        w.s(&self.lang);
        w.u8(self.has_catalog as u8);
        w.u32(self.entries.len() as u32);
        for e in &self.entries {
            for s in [&e.id, &e.pkgname, &e.name, &e.summary, &e.icon, &e.lite_icon, &e.origin, &e.version, &e.launchable, &e.hay] {
                w.s(s);
            }
            w.u8(e.kind.code());
            w.u16(e.cats);
            w.u8(e.tier);
            w.u32(e.mem);
            w.u32(e.rec_mem);
            w.u8(e.shots);
            w.u64(e.detail_at);
            w.u32(e.detail_len);
        }
        let path = index_path(dir, lang);
        let tmp = path.with_extension("part");
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&w.0)?;
        drop(f);
        std::fs::rename(&tmp, &path)
    }

    /// The saved index, when it is for these sources and this language.
    pub fn load(dir: &Path, lang: &Lang, fingerprint: u64) -> Option<Index> {
        let bytes = std::fs::read(index_path(dir, lang)).ok()?;
        let mut r = R { b: &bytes, pos: 0 };
        if r.take(4)? != MAGIC || r.u32()? != VERSION || r.u64()? != fingerprint {
            return None;
        }
        let l = r.s()?;
        if l != lang.full {
            return None;
        }
        let has_catalog = r.u8()? != 0;
        let n = r.u32()? as usize;
        let mut entries = Vec::with_capacity(n.min(200_000));
        for _ in 0..n {
            let (id, pkgname, name, summary, icon, lite_icon, origin, version, launchable, hay) = (r.s()?, r.s()?, r.s()?, r.s()?, r.s()?, r.s()?, r.s()?, r.s()?, r.s()?, r.s()?);
            entries.push(Entry {
                id,
                pkgname,
                name,
                summary,
                icon,
                lite_icon,
                origin,
                version,
                launchable,
                hay,
                kind: Kind::from_code(r.u8()?),
                cats: r.u16()?,
                tier: r.u8()?,
                mem: r.u32()?,
                rec_mem: r.u32()?,
                shots: r.u8()?,
                detail_at: r.u64()?,
                detail_len: r.u32()?,
            });
        }
        let details = details_path(dir, lang);
        if !details.is_file() {
            return None;
        }
        let mut ix = Index { entries, lang: l, fingerprint, has_catalog, details, ..Default::default() };
        ix.make_maps();
        Some(ix)
    }

    /// The page data of entry `i`, read from the details file.
    pub fn detail(&self, i: usize) -> Option<Detail> {
        let e = self.entries.get(i)?;
        let mut f = std::fs::File::open(&self.details).ok()?;
        f.seek(SeekFrom::Start(e.detail_at)).ok()?;
        let mut buf = vec![0u8; e.detail_len as usize];
        f.read_exact(&mut buf).ok()?;
        serde_json::from_slice(&buf).ok()
    }

    pub fn by_pkg(&self, name: &str) -> Option<usize> {
        self.by_pkg.get(name).copied()
    }

    pub fn by_id(&self, id: &str) -> Option<usize> {
        self.by_id.get(norm_id(id)).copied()
    }

    /// Entries matching every word of `q`, best first. Matches in the name
    /// count most, then the package name, keywords and summary.
    pub fn search(&self, q: &str, limit: usize) -> Vec<usize> {
        let words: Vec<String> = q.split_whitespace().map(str::to_lowercase).collect();
        if words.is_empty() {
            return Vec::new();
        }
        let mut hits: Vec<(i32, usize)> = Vec::new();
        'entries: for (i, e) in self.entries.iter().enumerate() {
            let mut score = 0i32;
            for w in &words {
                let Some(s) = word_score(&e.hay, w) else { continue 'entries };
                score += s;
            }
            if e.kind == Kind::Desktop {
                score += 5;
            }
            if !e.icon.is_empty() || !e.lite_icon.is_empty() {
                score += 3;
            }
            if e.is_lite() {
                score += 4;
            }
            hits.push((score, i));
        }
        hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| self.entries[a.1].name.len().cmp(&self.entries[b.1].name.len())));
        hits.truncate(limit);
        hits.into_iter().map(|(_, i)| i).collect()
    }

    /// Entries in a store category (an index into [`CATEGORIES`]), by name.
    pub fn in_category(&self, cat: usize) -> Vec<usize> {
        let bit = 1u16 << cat;
        let mut v: Vec<usize> = (0..self.entries.len()).filter(|&i| self.entries[i].cats & bit != 0 && self.entries[i].kind.is_app()).collect();
        v.sort_by_key(|&i| self.entries[i].name.to_lowercase());
        v
    }

    /// How many apps each category holds.
    pub fn category_counts(&self) -> [usize; CATEGORIES.len()] {
        let mut n = [0; CATEGORIES.len()];
        for e in &self.entries {
            if !e.kind.is_app() {
                continue;
            }
            for (i, c) in n.iter_mut().enumerate() {
                if e.cats & (1 << i) != 0 {
                    *c += 1;
                }
            }
        }
        n
    }

    /// Lite's own apps, desktop apps first. Looked for once: the home page asks at each frame.
    pub fn lite(&self) -> &[usize] {
        self.own.get_or_init(|| {
            let mut v: Vec<usize> = (0..self.entries.len()).filter(|&i| self.entries[i].is_lite()).collect();
            v.sort_by_cached_key(|&i| (self.entries[i].kind != Kind::Desktop, self.entries[i].name.to_lowercase()));
            v
        })
    }

    /// Apps worth showing big: with screenshots and an icon, the ones people know
    /// first, turning with the day so the home is not always the same.
    pub fn featured(&self, day: u64, n: usize, skip: impl Fn(&Entry) -> bool) -> Vec<usize> {
        let mut pool: Vec<usize> = (0..self.entries.len())
            .filter(|&i| {
                let e = &self.entries[i];
                e.kind == Kind::Desktop && e.shots > 0 && (!e.icon.is_empty() || !e.lite_icon.is_empty()) && !skip(e)
            })
            .collect();
        if pool.is_empty() {
            return pool;
        }
        pool.sort_by_cached_key(|&i| {
            let e = &self.entries[i];
            (!KNOWN.contains(&e.pkgname.as_str()), crate::fetch::fnv(e.id.as_bytes()) ^ day.wrapping_mul(0x9e3779b97f4a7c15))
        });
        pool.truncate(n);
        pool
    }
}

/// How well one search word fits an entry's search text, `None` when absent.
fn word_score(hay: &str, w: &str) -> Option<i32> {
    let mut parts = hay.split('\u{1}');
    let (name, pkg, keys, summary) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    if name.starts_with(w) {
        return Some(if name.len() == w.len() { 120 } else { 100 });
    }
    if pkg == w {
        return Some(90);
    }
    if name.split(|c: char| !c.is_alphanumeric()).any(|x| x.starts_with(w)) {
        return Some(80);
    }
    if name.contains(w) {
        return Some(60);
    }
    if pkg.contains(w) {
        return Some(50);
    }
    if keys.split(' ').any(|k| k.starts_with(w)) {
        return Some(40);
    }
    if summary.contains(w) {
        return Some(20);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(dir: &Path) -> Vec<Source> {
        let xml = dir.join("usr/share/swcatalog/xml");
        std::fs::create_dir_all(&xml).unwrap();
        std::fs::write(
            xml.join("fedora.xml"),
            r#"<components origin="fedora">
<component type="desktop-application"><id>org.gimp.GIMP</id><pkgname>gimp</pkgname><name>GNU Image Manipulation Program</name>
<summary>Create images and edit photographs</summary><description><p>Editor.</p></description>
<categories><category>Graphics</category></categories><keywords><keyword>photo</keyword></keywords>
<screenshots><screenshot type="default"><image type="source">https://x/s.png</image></screenshot></screenshots>
<icon type="remote" width="64">https://x/gimp.png</icon></component>
<component type="desktop-application"><id>org.inkscape.Inkscape</id><pkgname>inkscape</pkgname><name>Inkscape</name><summary>Vector graphics editor</summary>
<categories><category>Graphics</category></categories></component>
<component type="console-application"><id>htop</id><pkgname>htop</pkgname><name>htop</name><summary>Process viewer</summary>
<categories><category>System</category><category>Monitor</category></categories></component>
<component type="font"><id>dejavu</id><pkgname>fonts-dejavu</pkgname><name>DejaVu</name></component>
</components>"#,
        )
        .unwrap();
        let meta = dir.join("usr/share/metainfo");
        std::fs::create_dir_all(&meta).unwrap();
        std::fs::write(
            meta.join("lite-notes.metainfo.xml"),
            r#"<component type="desktop-application"><id>lite-notes</id><pkgname>lite-notes</pkgname><name>Notes</name><summary>Markdown notes</summary>
<categories><category>Office</category></categories><custom><value key="Lite::icon">apps/notes</value></custom></component>"#,
        )
        .unwrap();
        sources::discover(dir)
    }

    #[test]
    fn builds_saves_loads_and_searches() {
        let root = std::env::temp_dir().join(format!("lite-store-index-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let srcs = fixture(&root);
        let cache = root.join("cache");
        let lang = Lang::new("en_US.UTF-8");
        let (ix, st) = Index::open(&srcs, &root, &cache, &lang);
        assert!(st.rebuilt);
        assert_eq!(ix.entries.len(), 4, "the font is left out");
        assert!(ix.has_catalog);
        let (again, st) = Index::open(&srcs, &root, &cache, &lang);
        assert!(!st.rebuilt, "loaded from disk");
        assert_eq!(again.entries, ix.entries);
        let g = again.by_pkg("gimp").unwrap();
        assert_eq!(again.entries[g].icon, "https://x/gimp.png");
        let d = again.detail(g).unwrap();
        assert_eq!(d.description, "Editor.");
        assert_eq!(d.shots[0].url, "https://x/s.png");
        assert_eq!(again.search("gimp", 10), vec![g]);
        assert_eq!(again.search("photo", 10), vec![g]);
        assert_eq!(again.search("editor", 10).len(), 1, "Inkscape's summary");
        assert!(again.search("graphics editor", 10).contains(&again.by_pkg("inkscape").unwrap()));
        assert!(again.search("nothing-like-this", 10).is_empty());
        let n = again.lite();
        assert_eq!(n.len(), 1);
        assert_eq!(again.entries[n[0]].lite_icon, "apps/notes");
        let counts = again.category_counts();
        assert_eq!(counts[4], 2, "graphics");
        assert_eq!(again.in_category(8).len(), 1, "system");
        assert_eq!(again.featured(3, 4, |_| false), vec![g]);
        // Another language: its own files.
        let it = Lang::new("it_IT.UTF-8");
        let (_, st) = Index::open(&srcs, &root, &cache, &it);
        assert!(st.rebuilt);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
