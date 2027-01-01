//! Icons by name from the icon library: LiteAura's `web/ui/icon.js` and
//! `iconset-loader.js` for CPU-drawn apps.
//!
//! The library is a folder of SVG files (`scripts/sync-icons.py` copies it from
//! LiteAura): the base catalog in `base/` and the sets `infinity`,
//! `infinity-dark` and `frostedglass`, each with an `index.json` that lists the
//! names it ships and a tint palette for every coloured glyph. A name such as
//! `ui/close` resolves to
//!
//! 1. the active set's file, when its index lists the name (Infinity takes its
//!    dark artwork when the theme is dark),
//! 2. the theme's own `<theme dir>/<theme>/icons/<name>.svg`, when there is one,
//! 3. the base catalog,
//! 4. the name's alias ([`ALIASES`]), resolved the same way.
//!
//! Symbolic glyphs (drawn in `currentColor`) take the caller's color; coloured
//! artwork keeps its paint, or, with `icons.tint` on, has its palette moved onto
//! a ramp of the accent ([`tint_svg`]). The set and the tint are the theme keys
//! `icons.set` and `icons.tint`.
//!
//! A glyph is rendered once per name, size and (for the glyphs that need it)
//! color, and kept in memory: drawing it again copies pixels. Symbolic glyphs are
//! kept as coverage, so one rendering serves every color (hover fades cost
//! nothing). Each rendering is also written to `~/.cache/lite/icons/` as a PNG
//! named after its inputs and the file's modification time, so the next start of
//! an app reads pixels instead of parsing SVG. A theme change that moves the set,
//! the tint, the accent (with the tint on) or the theme's own icons drops the
//! memory cache.
//!
//! The library is looked up in `LITE_ICONS_DIR`, `$XDG_DATA_HOME/lite/icons`
//! (`~/.local/share/lite/icons`), `<each of XDG_DATA_DIRS>/lite/icons`, then
//! `<prefix>/share/lite/icons` next to the program. Surfaces have no scale factor
//! (one logical pixel is one buffer pixel), so sizes are in pixels.
//!
//! ```no_run
//! # use lite_ui::{icon, Canvas, rgba};
//! # fn paint(cv: &mut Canvas) {
//! icon::draw(cv, "ui/close", 100.0, 20.0, 16.0, rgba(232, 235, 242, 1.0));
//! let logo = icon::pixmap("apps/notes", 48, rgba(232, 235, 242, 1.0));
//! # }
//! ```

use std::cell::RefCell;
use std::collections::HashSet;
use std::hash::BuildHasherDefault;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::UNIX_EPOCH;

use resvg::tiny_skia::{Color, Pixmap, PremultipliedColorU8, Transform};
use resvg::usvg;
use serde_json::Value;

use crate::canvas::{blend_device, Canvas};
use crate::geom::px;
use crate::text::{Fx, FxMap};
use crate::theme;

/// The words of the theme key `icons.set`: the base catalog (KDE Slot-Beauty,
/// monochrome, the default), Infinity (coloured), FrostedGlass (glass tiles).
pub const SETS: &[&str] = &["slot-beauty", "infinity", "frostedglass"];

/// Names that fall back to another icon when neither the active set nor the
/// theme ships them (as in icon.js): the well-known folders exist in the
/// coloured sets only.
pub const ALIASES: &[(&str, &str)] = &[
    ("ui/folder-desktop", "ui/folder"),
    ("ui/folder-documents", "ui/folder"),
    ("ui/folder-downloads", "ui/folder"),
    ("ui/folder-music", "ui/folder"),
    ("ui/folder-pictures", "ui/folder"),
    ("ui/folder-public", "ui/folder"),
    ("ui/folder-templates", "ui/folder"),
    ("ui/folder-videos", "ui/folder"),
];

/// The darkest factor the tint applies to the accent (palette position 0).
pub const SHADE_FLOOR: f32 = 0.45;
/// The brightest factor (palette position 1): a touch of top light.
pub const SHADE_CEIL: f32 = 1.18;

/// Glyphs kept in memory before the cache starts over.
const MAX_GLYPHS: usize = 512;
/// Part of every disk cache name: raise it when rendering changes.
const RENDER_VERSION: u64 = 1;

/// The folder of the set chosen with `icons.set` (`None`: the base catalog).
/// Infinity has light and dark artwork; FrostedGlass one for both.
pub fn set_dir(choice: &str, dark: bool) -> Option<&'static str> {
    match choice {
        "infinity" if dark => Some("infinity-dark"),
        "infinity" => Some("infinity"),
        "frostedglass" => Some("frostedglass"),
        _ => None,
    }
}

/// Whether a theme with this background is dark (its luma under one half).
pub fn is_dark(background: Color) -> bool {
    let c = background;
    0.2126 * c.red() + 0.7152 * c.green() + 0.0722 * c.blue() < 0.5
}

/// Mixes `rgb` toward black (`t` < 1) or white (`t` > 1), like `shadeHex`.
fn shade(rgb: [u8; 3], t: f32) -> [u8; 3] {
    rgb.map(|c| {
        let c = c as f32;
        let v = if t <= 1.0 { c * t } else { c + (255.0 - c) * (t - 1.0) };
        // Math.round: halves go up.
        (v + 0.5).floor().clamp(0.0, 255.0) as u8
    })
}

fn hex(rgb: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])
}

/// The colors a palette's entries become for this accent: entry `(src, pos)`
/// becomes the accent shaded by `SHADE_FLOOR + (SHADE_CEIL - SHADE_FLOOR) * pos`.
pub fn tint_ramp(palette: &[(String, f32)], accent: [u8; 3]) -> Vec<String> {
    palette.iter().map(|(_, pos)| hex(shade(accent, SHADE_FLOOR + (SHADE_CEIL - SHADE_FLOOR) * pos))).collect()
}

/// Remaps every color of a palette onto the accent ramp, as `tintSvg` does: plain
/// text replacement, in palette order, of the lower and upper case spellings, so
/// fills and gradient stops alike follow the accent.
pub fn tint_svg(svg: &str, palette: &[(String, f32)], accent: [u8; 3]) -> String {
    let mut out = svg.to_string();
    for ((src, _), dest) in palette.iter().zip(tint_ramp(palette, accent)) {
        out = out.replace(src.as_str(), &dest).replace(&src.to_uppercase(), &dest);
    }
    out
}

// ---------- the library on disk ----------

/// Where the library may be, in lookup order.
pub fn library_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(d) = std::env::var_os("LITE_ICONS_DIR") {
        dirs.push(PathBuf::from(d));
    }
    if let Some(home) = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share"))) {
        dirs.push(home.join("lite/icons"));
    }
    let data = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    dirs.extend(data.split(':').filter(|d| !d.is_empty()).map(|d| Path::new(d).join("lite/icons")));
    if let Some(prefix) = std::env::current_exe().ok().and_then(|e| e.parent()?.parent().map(Path::to_path_buf)) {
        dirs.push(prefix.join("share/lite/icons"));
    }
    // A program run from the source tree (target/release) uses the tree's copy.
    dirs.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("../icons"));
    dirs.dedup();
    dirs
}

/// `$XDG_CACHE_HOME/lite/icons`, or `~/.cache/lite/icons`.
pub fn cache_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("lite/icons"))
}

/// An `index.json`: the names a set ships and the tint palettes of its
/// coloured glyphs (`[[hex, position], ...]`, position 0 the darkest paint).
#[derive(Default, Debug)]
pub struct Index {
    names: HashSet<Box<str>, BuildHasherDefault<Fx>>,
    tint: FxMap<Box<str>, Palette>,
}

impl Index {
    pub fn parse(text: &str) -> Index {
        let mut index = Index::default();
        let Ok(v) = serde_json::from_str::<Value>(text) else { return index };
        if let Some(groups) = v.get("names").and_then(Value::as_object) {
            for list in groups.values().filter_map(Value::as_array) {
                index.names.extend(list.iter().filter_map(Value::as_str).map(Into::into));
            }
        }
        if let Some(tint) = v.get("tint").and_then(Value::as_object) {
            for (name, pal) in tint {
                let pal: Vec<(String, f32)> = pal
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|e| Some((e.get(0)?.as_str()?.to_lowercase(), e.get(1)?.as_f64()? as f32)))
                    .collect();
                index.tint.insert(name.as_str().into(), pal.into());
            }
        }
        index
    }

    fn load(path: &Path) -> Index {
        std::fs::read_to_string(path).map(|t| Index::parse(&t)).unwrap_or_default()
    }

    pub fn has(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    pub fn palette(&self, name: &str) -> Option<&Palette> {
        self.tint.get(name)
    }
}

/// A tint palette: `(hex, position)` pairs.
pub type Palette = Rc<[(String, f32)]>;

/// How a glyph takes color.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Paint {
    /// Only `currentColor`: kept as coverage, drawn in any color.
    Symbolic,
    /// `currentColor` and colors of its own: rendered per caller color.
    Mixed,
    /// Its own colors only.
    Coloured,
}

impl Paint {
    /// Reads it from the SVG text: `currentColor`, and any `#rgb`/`#rrggbb` color.
    pub fn of(svg: &str) -> Paint {
        let current = svg.contains("currentColor");
        let b = svg.as_bytes();
        let own = b.iter().enumerate().any(|(i, &c)| {
            if c != b'#' {
                return false;
            }
            let digits = b[i + 1..].iter().take_while(|c| c.is_ascii_hexdigit()).count();
            let next = b.get(i + 1 + digits).copied().unwrap_or(b' ');
            (digits == 3 || digits == 6) && !next.is_ascii_alphanumeric() && next != b'_' && next != b'-'
        });
        match (current, own) {
            (true, false) => Paint::Symbolic,
            (true, true) => Paint::Mixed,
            _ => Paint::Coloured,
        }
    }
}

/// Where a name resolves, given the indexes and the theme's icon folders.
/// Returns the file and which index's palette applies.
pub fn resolve(root: &Path, set: Option<(&str, &Index)>, base: &Index, theme_dirs: &[PathBuf], name: &str) -> Option<PathBuf> {
    resolve_depth(root, set, base, theme_dirs, name, 0)
}

fn resolve_depth(root: &Path, set: Option<(&str, &Index)>, base: &Index, theme_dirs: &[PathBuf], name: &str, depth: u8) -> Option<PathBuf> {
    if name.is_empty() || name.contains("..") || name.starts_with('/') {
        return None;
    }
    if let Some((dir, index)) = set {
        if index.has(name) {
            return Some(root.join(dir).join(format!("{name}.svg")));
        }
    }
    for d in theme_dirs {
        let p = d.join(format!("{name}.svg"));
        if p.is_file() {
            return Some(p);
        }
    }
    if base.has(name) {
        return Some(root.join("base").join(format!("{name}.svg")));
    }
    let alias = ALIASES.iter().find(|(n, _)| *n == name).map(|(_, a)| *a)?;
    (depth < 4).then(|| resolve_depth(root, set, base, theme_dirs, alias, depth + 1))?
}

/// The tint palette of `name`: the active set's when it has two colors or more,
/// else the base catalog's (`paletteFor`).
fn palette_for(set: Option<&Index>, base: &Index, name: &str) -> Option<Palette> {
    if let Some(p) = set.and_then(|s| s.palette(name)).filter(|p| p.len() >= 2) {
        return Some(p.clone());
    }
    base.palette(name).filter(|p| !p.is_empty()).cloned()
}

// ---------- rendering ----------

/// A rendered glyph.
#[derive(Clone)]
pub enum Glyph {
    /// Coverage of a symbolic glyph, `side`×`side` bytes.
    Mask { side: u32, alpha: Rc<[u8]> },
    /// A colored glyph, premultiplied.
    Pix(Rc<Pixmap>),
}

/// Renders `svg` fitted into a `glyph`-pixel square centered in a `side`-pixel
/// one. `current` replaces `currentColor`.
fn render_svg(svg: &str, current: &str, side: u32, glyph: f32) -> Option<Pixmap> {
    let text;
    let data = if svg.contains("currentColor") {
        text = svg.replace("currentColor", current);
        text.as_str()
    } else {
        svg
    };
    let tree = usvg::Tree::from_data(data.as_bytes(), &crate::image::only_itself()).ok()?;
    let mut pm = Pixmap::new(side, side)?;
    let s = tree.size();
    let k = glyph / s.width().max(s.height());
    let dx = (side as f32 - s.width() * k) / 2.0;
    let dy = (side as f32 - s.height() * k) / 2.0;
    resvg::render(&tree, Transform::from_row(k, 0.0, 0.0, k, dx, dy), &mut pm.as_mut());
    Some(pm)
}

fn mask_of(pm: &Pixmap) -> Rc<[u8]> {
    pm.pixels().iter().map(|p| p.alpha()).collect()
}

/// Scales a pixmap's pixels by `a` (0..=255).
fn fade_pixels(pm: &mut Pixmap, a: u8) {
    if a == 255 {
        return;
    }
    let k = a as u16;
    let m = |v: u8| ((v as u16 * k + 127) / 255) as u8;
    for p in pm.pixels_mut() {
        let q = *p;
        *p = PremultipliedColorU8::from_rgba(m(q.red()), m(q.green()), m(q.blue()), m(q.alpha())).unwrap_or(q);
    }
}

/// A coverage mask painted in one color.
fn colorize(side: u32, alpha: &[u8], color: Color) -> Option<Pixmap> {
    let mut pm = Pixmap::new(side, side)?;
    let c = color.premultiply().to_color_u8();
    let m = |v: u8, a: u8| ((v as u16 * a as u16 + 127) / 255) as u8;
    for (p, &a) in pm.pixels_mut().iter_mut().zip(alpha) {
        if a != 0 {
            *p = PremultipliedColorU8::from_rgba(m(c.red(), a), m(c.green(), a), m(c.blue(), a), m(c.alpha(), a)).unwrap_or(*p);
        }
    }
    Some(pm)
}

/// src-over of a coverage mask in one color, on whole device pixels (`x`, `y`
/// in device pixels).
pub fn blend_mask_px(cv: &mut Canvas, alpha: &[u8], side: u32, x: i32, y: i32, color: Color) {
    let c = color.premultiply().to_color_u8();
    let src = [c.red() as u16, c.green() as u16, c.blue() as u16, c.alpha() as u16];
    if src[3] == 0 {
        return;
    }
    let (ox, oy) = cv.origin();
    let (rw, rh) = (cv.raw_width() as i32, cv.raw_height() as i32);
    let stride = rw as usize * 4;
    let data = cv.data_mut();
    let n = side as i32;
    let (i0, i1) = ((ox - x).max(0), (rw + ox - x).min(n));
    for j in (oy - y).max(0)..(rh + oy - y).min(n) {
        let row = &alpha[(j * n) as usize..((j + 1) * n) as usize];
        let line = (y + j - oy) as usize * stride;
        for i in i0..i1 {
            let a = row[i as usize] as u16;
            if a == 0 {
                continue;
            }
            let di = line + (x + i - ox) as usize * 4;
            let d = &mut data[di..di + 4];
            // Source = color * coverage; then src-over.
            let sa = (src[3] * a + 127) / 255;
            let inv = 255 - sa;
            for k in 0..4 {
                let s = (src[k] * a + 127) / 255;
                let t = d[k] as u16 * inv + 128;
                d[k] = (s + ((t + (t >> 8)) >> 8)).min(255) as u8;
            }
        }
    }
}

/// src-over of a premultiplied pixmap at an opacity (0..=255), on whole device
/// pixels.
fn blend_faded_px(cv: &mut Canvas, pm: &Pixmap, x: i32, y: i32, opacity: u8) {
    if opacity == 255 {
        return blend_device(cv, pm.as_ref(), 0, 0, pm.width(), pm.height(), x, y);
    }
    let (ox, oy) = cv.origin();
    let (rw, rh) = (cv.raw_width() as i32, cv.raw_height() as i32);
    let stride = rw as usize * 4;
    let (n, src) = (pm.width() as i32, pm.data());
    let k = opacity as u16;
    let data = cv.data_mut();
    for j in (oy - y).max(0)..(rh + oy - y).min(pm.height() as i32) {
        for i in (ox - x).max(0)..(rw + ox - x).min(n) {
            let si = ((j * n + i) * 4) as usize;
            let s = [0, 1, 2, 3].map(|c| (src[si + c] as u16 * k + 127) / 255);
            if s[3] == 0 {
                continue;
            }
            let di = (y + j - oy) as usize * stride + (x + i - ox) as usize * 4;
            let d = &mut data[di..di + 4];
            let inv = 255 - s[3];
            for c in 0..4 {
                let t = d[c] as u16 * inv + 128;
                d[c] = (s[c] + ((t + (t >> 8)) >> 8)).min(255) as u8;
            }
        }
    }
}

/// FNV-1a: a stable hash for the disk cache names.
#[derive(Clone, Copy)]
pub struct Stable(u64);

impl Stable {
    pub fn new() -> Stable {
        Stable(0xcbf2_9ce4_8422_2325)
    }
    pub fn bytes(mut self, b: &[u8]) -> Stable {
        for &x in b {
            self.0 = (self.0 ^ x as u64).wrapping_mul(0x0100_0000_01b3);
        }
        // A separator, so ("ab", "c") and ("a", "bc") differ.
        self.0 = (self.0 ^ 0xff).wrapping_mul(0x0100_0000_01b3);
        self
    }
    pub fn num(self, v: u64) -> Stable {
        self.bytes(&v.to_le_bytes())
    }
    pub fn finish(self) -> u64 {
        self.0
    }
}

impl Default for Stable {
    fn default() -> Stable {
        Stable::new()
    }
}

/// The inputs of one rendering, as the disk cache names them.
pub struct RenderKey<'a> {
    pub path: &'a Path,
    /// Modification time of the file, in nanoseconds.
    pub mtime: u64,
    pub side: u32,
    /// The glyph's size in quarter pixels.
    pub quarter: u32,
    /// The caller's color, for [`Paint::Mixed`] glyphs only (else 0).
    pub color: u32,
    /// The ramp the tint gives the palette (empty: no tint).
    pub ramp: &'a [String],
}

impl RenderKey<'_> {
    /// The cache file's name: a hash of every input.
    pub fn file_name(&self) -> String {
        let mut h = Stable::new().num(RENDER_VERSION).bytes(self.path.as_os_str().as_encoded_bytes());
        h = h.num(self.mtime).num(self.side as u64).num(self.quarter as u64).num(self.color as u64);
        for c in self.ramp {
            h = h.bytes(c.as_bytes());
        }
        format!("{:016x}.png", h.finish())
    }
}

// ---------- the cache ----------

/// What a theme decides about icons.
#[derive(Clone, PartialEq, Debug, Default)]
struct Config {
    set: Option<&'static str>,
    tint: bool,
    accent: [u8; 3],
    theme: String,
}

impl Config {
    fn of(t: &theme::Theme) -> Config {
        let a = t.color("palette.accent").to_color_u8();
        let tint = t.flag("icons.tint");
        Config {
            set: set_dir(t.choice("icons.set"), is_dark(t.color("palette.background"))),
            tint,
            // The accent only matters to tinted icons.
            accent: if tint { [a.red(), a.green(), a.blue()] } else { [0; 3] },
            theme: t.base.clone(),
        }
    }
}

/// A resolved name.
struct Source {
    path: PathBuf,
    mtime: u64,
    paint: Paint,
    /// From the plain catalog, in its own colors: a list draws it in its ink.
    plain: bool,
    /// The accent ramp of its palette, when tinted.
    ramp: Option<(Palette, Vec<String>)>,
}

#[derive(Clone, Copy, PartialEq)]
struct GlyphKey {
    side: u32,
    quarter: u32,
    color: u32,
}

struct Slot {
    src: Option<Rc<Source>>,
    glyphs: Vec<(GlyphKey, Option<Glyph>)>,
}

#[derive(Default)]
struct Lib {
    seen_theme: Option<u64>,
    cfg: Config,
    /// Bumped when the icons may look different.
    generation: u64,
    root: Option<Option<PathBuf>>,
    base: Option<Rc<Index>>,
    sets: Vec<(&'static str, Rc<Index>)>,
    theme_dirs: Vec<PathBuf>,
    names: FxMap<Box<str>, Slot>,
    glyphs: usize,
    cache: Option<Option<PathBuf>>,
    warned: bool,
}

thread_local! {
    static LIB: RefCell<Lib> = RefCell::new(Lib::default());
}

fn color_key(c: Color) -> u32 {
    let c = c.to_color_u8();
    u32::from_be_bytes([c.red(), c.green(), c.blue(), c.alpha()])
}

impl Lib {
    /// Follows the theme: a change of what icons depend on starts the cache over.
    fn sync(&mut self) {
        // The theme's own accent, not a page's: glyphs are kept for every window.
        let g = theme::base_generation();
        if self.seen_theme == Some(g) {
            return;
        }
        self.seen_theme = Some(g);
        let cfg = Config::of(&theme::base());
        if self.root.is_some() && cfg == self.cfg {
            return;
        }
        self.theme_dirs = theme::icon_dirs(&cfg.theme).into_iter().filter(|d| d.is_dir()).collect();
        self.cfg = cfg;
        self.names.clear();
        self.glyphs = 0;
        self.generation += 1;
    }

    fn root(&mut self) -> Option<PathBuf> {
        if self.root.is_none() {
            let found = library_dirs().into_iter().find(|d| d.join("base/index.json").is_file());
            if found.is_none() && !self.warned {
                self.warned = true;
                eprintln!("lite-ui icon: no icon library (base/index.json) in {:?}; set LITE_ICONS_DIR", library_dirs());
            }
            self.root = Some(found);
        }
        self.root.clone().flatten()
    }

    fn index(&mut self, root: &Path, dir: &'static str) -> Rc<Index> {
        if let Some((_, i)) = self.sets.iter().find(|(d, _)| *d == dir) {
            return i.clone();
        }
        let i = Rc::new(Index::load(&root.join(dir).join("index.json")));
        self.sets.push((dir, i.clone()));
        i
    }

    fn base(&mut self, root: &Path) -> Rc<Index> {
        if self.base.is_none() {
            self.base = Some(Rc::new(Index::load(&root.join("base/index.json"))));
        }
        self.base.clone().unwrap_or_default()
    }

    fn source(&mut self, name: &str) -> Option<Rc<Source>> {
        let (set, themed) = (self.cfg.set, std::mem::take(&mut self.theme_dirs));
        let src = self.source_in(set, &themed, name);
        self.theme_dirs = themed;
        src
    }

    /// Where `name` resolves with set folder `set` and the theme's icon folders.
    fn source_in(&mut self, set: Option<&'static str>, theme_dirs: &[PathBuf], name: &str) -> Option<Rc<Source>> {
        let root = self.root()?;
        let base = self.base(&root);
        let set = set.map(|d| (d, self.index(&root, d)));
        let path = resolve(&root, set.as_ref().map(|(d, i)| (*d, &**i)), &base, theme_dirs, name)?;
        let meta = std::fs::metadata(&path).ok()?;
        let mtime = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as u64);
        let svg = std::fs::read_to_string(&path).ok()?;
        let paint = Paint::of(&svg);
        let ramp = if self.cfg.tint && paint != Paint::Symbolic {
            palette_for(set.as_ref().map(|(_, i)| &**i), &base, name).map(|p| {
                let r = tint_ramp(&p, self.cfg.accent);
                (p, r)
            })
        } else {
            None
        };
        let plain = paint == Paint::Coloured && ramp.is_none() && path.starts_with(root.join("base/ui"));
        Some(Rc::new(Source { path, mtime, paint, plain, ramp }))
    }

    fn plain(&self, name: &str) -> bool {
        self.names.get(name).and_then(|s| s.src.as_ref()).is_some_and(|s| s.plain)
    }

    fn cache_dir(&mut self) -> Option<PathBuf> {
        if self.cache.is_none() {
            self.cache = Some(cache_dir());
        }
        self.cache.clone().flatten()
    }

    /// Renders (or reads from the disk cache) one glyph.
    fn make(&mut self, src: &Source, key: GlyphKey, glyph: f32, color: Color) -> Option<Glyph> {
        let empty = Vec::new();
        let rk = RenderKey {
            path: &src.path,
            mtime: src.mtime,
            side: key.side,
            quarter: key.quarter,
            color: key.color,
            ramp: src.ramp.as_ref().map_or(&empty, |(_, r)| r),
        };
        let file = self.cache_dir().map(|d| d.join(rk.file_name()));
        let pm = match file.as_ref().and_then(|f| std::fs::read(f).ok()).and_then(|b| Pixmap::decode_png(&b).ok()) {
            Some(pm) if pm.width() == key.side && pm.height() == key.side => pm,
            _ => {
                let svg = std::fs::read_to_string(&src.path).ok()?;
                let svg = match &src.ramp {
                    Some((pal, _)) => tint_svg(&svg, pal, self.cfg.accent),
                    None => svg,
                };
                let c = color.to_color_u8();
                let current = match src.paint {
                    Paint::Symbolic => "#000000".to_string(),
                    _ => hex([c.red(), c.green(), c.blue()]),
                };
                let mut pm = render_svg(&svg, &current, key.side, glyph)?;
                if src.paint == Paint::Mixed {
                    fade_pixels(&mut pm, c.alpha());
                }
                if let Some(f) = &file {
                    write_cache(f, &pm);
                }
                pm
            }
        };
        // An icon that renders to nothing is no icon: callers draw their fallback.
        if pm.pixels().iter().all(|p| p.alpha() == 0) {
            return None;
        }
        Some(match src.paint {
            Paint::Symbolic => Glyph::Mask { side: key.side, alpha: mask_of(&pm) },
            _ => Glyph::Pix(Rc::new(pm)),
        })
    }

    /// The glyph of `name` in a `side` square, the artwork `glyph` pixels wide.
    fn glyph(&mut self, name: &str, side: u32, glyph: f32, color: Color) -> Option<(Glyph, Paint)> {
        self.sync();
        if !self.names.contains_key(name) {
            let src = self.source(name);
            self.names.insert(name.into(), Slot { src, glyphs: Vec::new() });
        }
        let src = self.names.get(name)?.src.clone()?;
        let key = GlyphKey {
            side,
            quarter: (glyph * 4.0).round() as u32,
            color: if src.paint == Paint::Mixed { color_key(color) } else { 0 },
        };
        if let Some((_, g)) = self.names.get(name)?.glyphs.iter().find(|(k, _)| *k == key) {
            return g.clone().map(|g| (g, src.paint));
        }
        if self.glyphs >= MAX_GLYPHS {
            for s in self.names.values_mut() {
                s.glyphs.clear();
            }
            self.glyphs = 0;
        }
        let g = self.make(&src, key, glyph, color);
        self.glyphs += 1;
        self.names.get_mut(name)?.glyphs.push((key, g.clone()));
        g.map(|g| (g, src.paint))
    }
}

fn write_cache(path: &Path, pm: &Pixmap) {
    let Some(dir) = path.parent() else { return };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let Ok(png) = pm.encode_png() else { return };
    // Written aside and renamed: another app starting at the same time never
    // reads half a file.
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    if std::fs::write(&tmp, png).is_ok() && std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Draws `name` in a square of side `s` centered on (`cx`, `cy`); symbolic
/// glyphs in `color`, coloured ones in their own paint (at `color`'s opacity).
/// The plain catalog's few coloured glyphs (the folder) take `color` as well, so that
/// they look like their neighbours in a list; [`draw_own`] keeps their paint.
/// False when the name resolves to nothing (the caller may draw a fallback).
pub fn draw(cv: &mut Canvas, name: &str, cx: f32, cy: f32, s: f32, color: Color) -> bool {
    draw_as(cv, name, cx, cy, s, color, true)
}

/// [`draw`] for a thing itself, not an entry about it (a folder among files): coloured
/// glyphs always in their own paint.
pub fn draw_own(cv: &mut Canvas, name: &str, cx: f32, cy: f32, s: f32, color: Color) -> bool {
    draw_as(cv, name, cx, cy, s, color, false)
}

thread_local!(static ASKED: std::cell::RefCell<Option<Option<String>>> = const { std::cell::RefCell::new(None) });

/// The catalog name of the glyph that `f` draws, also when `f` is an application's own.
pub fn name_drawn(f: crate::icons::IconFn) -> Option<String> {
    let mut pm = crate::tiny_skia::Pixmap::new(1, 1)?;
    ASKED.with_borrow_mut(|a| *a = Some(None));
    f(&mut Canvas::new(pm.as_mut(), 0, 0, 1, 1), 0.0, 0.0, 1.0, Color::BLACK);
    ASKED.with_borrow_mut(Option::take).flatten()
}

fn draw_as(cv: &mut Canvas, name: &str, cx: f32, cy: f32, s: f32, color: Color, ink: bool) -> bool {
    if ASKED.with_borrow_mut(|n| n.as_mut().map(|n| *n = Some(name.to_string())).is_some()) {
        return true;
    }
    if s <= 0.0 {
        return false;
    }
    let lside = s.ceil() + 2.0;
    if !cv.visible(cx - lside / 2.0, cy - lside / 2.0, lside, lside) {
        // Off the damaged area: nothing to paint, and the name is not looked up.
        return true;
    }
    crate::access::glyph(cv, name, cx, cy);
    crate::trace::icon(cv, name, cx, cy, s, color);
    // Rendered at the device resolution: sharp at any scale.
    let k = cv.scale();
    let (s, cx, cy) = (s * k, cx * k, cy * k);
    let side = s.ceil() as u32 + 2;
    let (x, y) = (px(cx - side as f32 / 2.0) as i32, px(cy - side as f32 / 2.0) as i32);
    let Some((g, paint)) = LIB.with(|l| l.borrow_mut().glyph(name, side, s, color)) else { return false };
    match g {
        Glyph::Mask { side, alpha } => blend_mask_px(cv, &alpha, side, x, y, color),
        Glyph::Pix(pm) if ink && LIB.with(|l| l.borrow().plain(name)) => blend_mask_px(cv, &mask_of(&pm), pm.width(), x, y, color),
        // A mixed glyph was rendered in this very color, opacity included.
        Glyph::Pix(pm) if paint == Paint::Mixed => blend_faded_px(cv, &pm, x, y, 255),
        Glyph::Pix(pm) => blend_faded_px(cv, &pm, x, y, color.to_color_u8().alpha()),
    }
    true
}

/// `name` as a `size`×`size` pixmap (the artwork fills it): symbolic glyphs in
/// `color`. Kept in memory until the icons change; `None` when the name resolves
/// to nothing.
pub fn pixmap(name: &str, size: u32, color: Color) -> Option<Rc<Pixmap>> {
    LIB.with(|l| {
        let mut l = l.borrow_mut();
        let (g, paint) = l.glyph(name, size, size as f32, color)?;
        match g {
            Glyph::Pix(pm) => Some(pm),
            Glyph::Mask { side, alpha } => {
                // Painted once per color, kept beside the coverage.
                debug_assert_eq!(paint, Paint::Symbolic);
                let key = GlyphKey { side, quarter: u32::MAX, color: color_key(color) };
                if let Some((_, Some(Glyph::Pix(pm)))) = l.names.get(name)?.glyphs.iter().find(|(k, _)| *k == key) {
                    return Some(pm.clone());
                }
                let pm = Rc::new(colorize(side, &alpha, color)?);
                l.glyphs += 1;
                l.names.get_mut(name)?.glyphs.push((key, Some(Glyph::Pix(pm.clone()))));
                Some(pm)
            }
        }
    })
}

/// Whether `name` resolves to a file (in the active set, the theme or the base).
pub fn exists(name: &str) -> bool {
    LIB.with(|l| {
        let mut l = l.borrow_mut();
        l.sync();
        if !l.names.contains_key(name) {
            let src = l.source(name);
            l.names.insert(name.into(), Slot { src, glyphs: Vec::new() });
        }
        l.names.get(name).is_some_and(|s| s.src.is_some())
    })
}

/// The file `name` resolves to with the current theme.
pub fn path(name: &str) -> Option<PathBuf> {
    exists(name).then(|| LIB.with(|l| l.borrow().names.get(name).and_then(|s| s.src.as_ref().map(|s| s.path.clone()))))?
}

/// Counts the changes of how icons look (set, tint, accent with the tint, the
/// theme's icons): a cache of drawings with icons in them is stale when it moves.
pub fn generation() -> u64 {
    LIB.with(|l| {
        let mut l = l.borrow_mut();
        l.sync();
        l.generation
    })
}

/// Drops every glyph kept in memory (the disk cache stays).
pub fn clear() {
    LIB.with(|l| {
        let mut l = l.borrow_mut();
        l.names.clear();
        l.glyphs = 0;
        l.generation += 1;
    });
}

/// Draws `name` from the set `choice` (an `icons.set` word) whatever the theme
/// says, for previews of the sets. Not cached in memory beyond the disk cache:
/// call it for a few glyphs, from a drawing kept by the caller.
pub fn preview(choice: &str, name: &str, size: u32, color: Color) -> Option<Pixmap> {
    LIB.with(|l| {
        let mut l = l.borrow_mut();
        l.sync();
        let dark = is_dark(theme::current().color("palette.background"));
        let src = l.source_in(set_dir(choice, dark), &[], name)?;
        let key = GlyphKey { side: size, quarter: size * 4, color: if src.paint == Paint::Mixed { color_key(color) } else { 0 } };
        // Through the disk cache, like any glyph.
        match l.make(&src, key, size as f32, color)? {
            Glyph::Mask { side, alpha } => colorize(side, &alpha, color),
            Glyph::Pix(pm) => Some(Rc::try_unwrap(pm).unwrap_or_else(|pm| (*pm).clone())),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(json: &str) -> Index {
        Index::parse(json)
    }

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lite-icon-test-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn resolution_order() {
        let root = tmp("order");
        let base = index(r#"{"names":{"ui":["ui/close","ui/folder","ui/save"]}}"#);
        let set = index(r#"{"names":{"ui":["ui/close"]}}"#);
        let theme = root.join("theme-icons");
        std::fs::create_dir_all(theme.join("ui")).unwrap();
        std::fs::write(theme.join("ui/save.svg"), "<svg/>").unwrap();
        let dirs = [theme.clone()];
        // The set first, when it ships the name.
        assert_eq!(resolve(&root, Some(("infinity", &set)), &base, &dirs, "ui/close"), Some(root.join("infinity/ui/close.svg")));
        // Then the theme's own file.
        assert_eq!(resolve(&root, Some(("infinity", &set)), &base, &dirs, "ui/save"), Some(theme.join("ui/save.svg")));
        // Then the base catalog.
        assert_eq!(resolve(&root, Some(("infinity", &set)), &base, &dirs, "ui/folder"), Some(root.join("base/ui/folder.svg")));
        assert_eq!(resolve(&root, None, &base, &[], "ui/close"), Some(root.join("base/ui/close.svg")));
        assert_eq!(resolve(&root, None, &base, &[], "ui/nothing"), None);
        assert_eq!(resolve(&root, None, &base, &[], "../etc/passwd"), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn aliases() {
        let root = PathBuf::from("/lib");
        let base = index(r#"{"names":{"ui":["ui/folder"]}}"#);
        let set = index(r#"{"names":{"ui":["ui/folder-music"]}}"#);
        // Base only: the well-known folder falls back to the plain one.
        assert_eq!(resolve(&root, None, &base, &[], "ui/folder-music"), Some(root.join("base/ui/folder.svg")));
        // A set that ships it wins.
        assert_eq!(resolve(&root, Some(("infinity", &set)), &base, &[], "ui/folder-music"), Some(root.join("infinity/ui/folder-music.svg")));
        assert!(ALIASES.iter().all(|(_, to)| *to == "ui/folder"));
    }

    #[test]
    fn dark_variant() {
        assert_eq!(set_dir("infinity", true), Some("infinity-dark"));
        assert_eq!(set_dir("infinity", false), Some("infinity"));
        assert_eq!(set_dir("frostedglass", true), Some("frostedglass"));
        assert_eq!(set_dir("frostedglass", false), Some("frostedglass"));
        assert_eq!(set_dir("slot-beauty", true), None);
        assert!(is_dark(theme::parse_hex("#141720").unwrap()), "night");
        assert!(!is_dark(theme::parse_hex("#f3f4f7").unwrap()), "light");
    }

    #[test]
    fn tint_mapping() {
        // The same numbers as tintSvg: t = 0.45 + 0.73 * pos, then shadeHex.
        let pal = vec![("#3a435f".to_string(), 0.12), ("#5294e2".to_string(), 0.784), ("#739bd9".to_string(), 0.95)];
        let accent = [0x6f, 0xa8, 0xff];
        let ramp = tint_ramp(&pal, accent);
        // pos 0.12: t = 0.5376 -> 111*t = 59.67 -> 60 (0x3c), 168*t = 90.3 -> 90, 255*t = 137.1 -> 137
        assert_eq!(ramp[0], "#3c5a89");
        // pos 0.95: t = 1.1435 -> toward white by 0.1435
        let w = |c: f32| (c + (255.0 - c) * 0.1435 + 0.5).floor() as u8;
        assert_eq!(ramp[2], hex([w(111.0), w(168.0), w(255.0)]));
        let svg = r##"<stop style="stop-color:#5294E2"/><path fill="#3a435f"/><path fill="#ffffff"/>"##;
        let out = tint_svg(svg, &pal, accent);
        assert!(out.contains(&ramp[0]) && out.contains(&ramp[1]), "{out}");
        assert!(!out.to_lowercase().contains("#5294e2") && !out.contains("#3a435f"));
        assert!(out.contains("#ffffff"), "colors outside the palette stay");
    }

    #[test]
    fn paint_kinds() {
        assert_eq!(Paint::of(r#"<svg fill="currentColor"><path d="M0 0"/></svg>"#), Paint::Symbolic);
        assert_eq!(Paint::of(r##"<svg><path fill="currentColor"/><path fill="#ff0000"/></svg>"##), Paint::Mixed);
        assert_eq!(Paint::of(r##"<svg><path fill="#f00"/></svg>"##), Paint::Coloured);
        // A reference to an id is not a color.
        assert_eq!(Paint::of(r##"<svg fill="currentColor"><use href="#abc123def"/><path fill="url(#a)"/></svg>"##), Paint::Symbolic);
    }

    #[test]
    fn cache_keys() {
        let p = PathBuf::from("/x/base/ui/close.svg");
        let k = |mtime, side, quarter, color, ramp: &[String]| RenderKey { path: &p, mtime, side, quarter, color, ramp }.file_name();
        let a = k(1, 18, 64, 0, &[]);
        assert_eq!(a, k(1, 18, 64, 0, &[]), "stable");
        assert!(a.ends_with(".png") && a.len() == 20);
        assert_ne!(a, k(2, 18, 64, 0, &[]), "the file changed");
        assert_ne!(a, k(1, 20, 64, 0, &[]), "another size");
        assert_ne!(a, k(1, 18, 65, 0, &[]));
        assert_ne!(a, k(1, 18, 64, 0xff0000ff, &[]), "another color");
        assert_ne!(a, k(1, 18, 64, 0, &["#123456".to_string()]), "tinted");
        let q = PathBuf::from("/x/infinity/ui/close.svg");
        assert_ne!(a, RenderKey { path: &q, mtime: 1, side: 18, quarter: 64, color: 0, ramp: &[] }.file_name(), "another set");
    }

    #[test]
    fn index_parse() {
        let i = index(r##"{"names":{"ui":["ui/folder"],"apps":["apps/notes"]},"tint":{"ui/folder":[["#3A435F",0.12],["#2c5ba0",0.286]]}}"##);
        assert!(i.has("ui/folder") && i.has("apps/notes") && !i.has("ui/close"));
        let p = i.palette("ui/folder").unwrap();
        assert_eq!(p[0], ("#3a435f".to_string(), 0.12));
        assert!(palette_for(None, &i, "ui/folder").is_some());
        let set = index(r##"{"names":{"ui":["ui/folder"]},"tint":{"ui/folder":[["#000000",0.1]]}}"##);
        assert_eq!(palette_for(Some(&set), &i, "ui/folder").unwrap().len(), 2, "a one-color set palette falls back to the base one");
    }

    #[test]
    fn renders_the_library() {
        // The copy in the source tree: every glyph of every set parses and paints.
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../icons");
        if !root.join("base/index.json").is_file() {
            return;
        }
        for dir in ["base", "infinity", "infinity-dark", "frostedglass"] {
            let index = Index::load(&root.join(dir).join("index.json"));
            assert!(!index.names.is_empty(), "{dir}");
            for name in &index.names {
                let svg = std::fs::read_to_string(root.join(dir).join(format!("{name}.svg"))).unwrap();
                let pm = render_svg(&svg, "#000000", 18, 16.0).unwrap_or_else(|| panic!("{dir}/{name}"));
                assert!(pm.pixels().iter().any(|p| p.alpha() != 0), "{dir}/{name} paints nothing");
            }
        }
    }

    #[test]
    fn mask_blend_matches_color() {
        let mut pm = Pixmap::new(4, 4).unwrap();
        let alpha: Vec<u8> = vec![255; 4];
        {
            let mut cv = Canvas::new(pm.as_mut(), 0, 0, 4, 4);
            blend_mask_px(&mut cv, &alpha, 2, 1, 1, Color::from_rgba8(10, 20, 30, 255));
        }
        let p = pm.pixel(1, 1).unwrap();
        assert_eq!((p.red(), p.green(), p.blue(), p.alpha()), (10, 20, 30, 255));
        assert_eq!(pm.pixel(0, 0).unwrap().alpha(), 0);
    }
}
