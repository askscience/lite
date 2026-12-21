//! AppStream: the description of software every distribution publishes.
//!
//! Three shapes carry the same components, read here without libappstream
//! (the store is a static musl program):
//!
//! - collection XML (`<components>`): Fedora, openSUSE, Alpine
//!   (alpine-appstream-downloader), Flathub-style catalogues, Lite's own;
//! - DEP-11 YAML: Debian and Ubuntu;
//! - metainfo XML (`<component>`, one file per installed app) in
//!   `/usr/share/metainfo`.
//!
//! Text is kept in one language only: the user's when the catalogue has it,
//! else the untranslated (English) one. That keeps the index small and its
//! search simple.

pub mod xml;
pub mod yaml;

/// What kind of software a component is (AppStream `type`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Kind {
    #[default]
    Desktop,
    Console,
    Addon,
    Font,
    Codec,
    Runtime,
    Driver,
    Generic,
    Other,
}

impl Kind {
    pub fn parse(s: &str) -> Kind {
        match s.trim() {
            "desktop-application" | "desktop" | "desktop-app" | "" => Kind::Desktop,
            "console-application" => Kind::Console,
            "addon" => Kind::Addon,
            "font" => Kind::Font,
            "codec" => Kind::Codec,
            "runtime" => Kind::Runtime,
            "driver" | "firmware" => Kind::Driver,
            "generic" => Kind::Generic,
            _ => Kind::Other,
        }
    }

    pub fn code(self) -> u8 {
        self as u8
    }

    pub fn from_code(c: u8) -> Kind {
        [Kind::Desktop, Kind::Console, Kind::Addon, Kind::Font, Kind::Codec, Kind::Runtime, Kind::Driver, Kind::Generic, Kind::Other]
            .get(c as usize)
            .copied()
            .unwrap_or(Kind::Other)
    }

    /// Shown on the store's pages (apps, not libraries or firmware).
    pub fn is_app(self) -> bool {
        matches!(self, Kind::Desktop | Kind::Console)
    }
}

/// Where an icon comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum IconKind {
    /// A name in the icon theme (`/usr/share/icons/hicolor/...`).
    #[default]
    Stock,
    /// A file in the catalogue's icon cache (`<base>/icons/<origin>/<size>/<name>`).
    Cached,
    /// An http(s) URL.
    Remote,
    /// An absolute path.
    Local,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Icon {
    pub kind: IconKind,
    pub value: String,
    pub width: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shot {
    pub caption: String,
    /// The full picture.
    pub url: String,
    /// A thumbnail at least ~400 px wide when the catalogue has one, else empty.
    pub thumb: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Release {
    pub version: String,
    /// Unix seconds (0 unknown).
    pub timestamp: i64,
    /// What changed, as plain text (see [`Component::description`]).
    pub notes: String,
}

/// One piece of software, as the store keeps it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Component {
    pub id: String,
    pub kind: Kind,
    /// The package that installs it (empty: not installable as a package,
    /// e.g. a Flatpak-only entry).
    pub pkgname: String,
    pub name: String,
    pub summary: String,
    /// Plain text: paragraphs separated by a blank line, list items as lines
    /// starting with "• ".
    pub description: String,
    pub developer: String,
    pub license: String,
    pub homepage: String,
    pub categories: Vec<String>,
    pub keywords: Vec<String>,
    pub icons: Vec<Icon>,
    pub screenshots: Vec<Shot>,
    pub releases: Vec<Release>,
    /// The desktop entry id it installs (`org.gimp.GIMP.desktop`).
    pub launchable: String,
    /// The catalogue it came from (`debian-trixie-main`, `lite`).
    pub origin: String,
    /// The catalogue's base for relative media URLs.
    pub media_base: String,
    /// OARS content rating: the strongest level among its attributes
    /// (0 none, 1 mild, 2 moderate, 3 intense).
    pub content: u8,
    /// Memory it requires and recommends (MiB, 0 unknown).
    pub requires_memory: u32,
    pub recommends_memory: u32,
    /// Lite's own keys (`<custom>`): the lowest machine tier it runs on
    /// (`Lite::tier`) and its glyph in the icon library (`Lite::icon`).
    pub lite_tier: String,
    pub lite_icon: String,
}

impl Component {
    /// The best icon for `side` pixels: a cached or local file at least that
    /// big, else the biggest; stock names last (they need a theme lookup).
    pub fn best_icon(&self, side: u32) -> Option<&Icon> {
        let rank = |i: &Icon| -> (u8, u32) {
            let kind = match i.kind {
                IconKind::Cached | IconKind::Local => 3,
                IconKind::Remote => 2,
                IconKind::Stock => 1,
            };
            // Big enough beats bigger.
            let fit = if i.width >= side { 100_000 - i.width } else { i.width };
            (kind, fit)
        };
        self.icons.iter().max_by_key(|i| rank(i))
    }

    /// The newest release.
    pub fn latest(&self) -> Option<&Release> {
        self.releases.iter().max_by(|a, b| a.timestamp.cmp(&b.timestamp).then_with(|| version_cmp(&a.version, &b.version)))
    }

    /// Whether this is one of Lite's own packages.
    pub fn is_lite(&self) -> bool {
        self.origin == "lite" || self.pkgname.starts_with("lite-")
    }

    /// Fills what `other` (the same id from another source) has and this lacks.
    pub fn absorb(&mut self, other: Component) {
        macro_rules! fill {
            ($($f:ident),*) => {$( if self.$f.is_empty() { self.$f = other.$f; } )*};
        }
        fill!(pkgname, name, summary, description, developer, license, homepage, categories, keywords, icons, screenshots, releases, launchable, media_base, lite_tier, lite_icon);
        if self.content == 0 {
            self.content = other.content;
        }
        if self.requires_memory == 0 {
            self.requires_memory = other.requires_memory;
        }
        if self.recommends_memory == 0 {
            self.recommends_memory = other.recommends_memory;
        }
    }

    /// A relative media URL made absolute with the catalogue's base.
    pub fn media_url(&self, url: &str) -> String {
        if url.contains("://") || url.starts_with('/') || self.media_base.is_empty() {
            url.to_string()
        } else {
            format!("{}/{}", self.media_base.trim_end_matches('/'), url.trim_start_matches('/'))
        }
    }
}

/// Compares two version strings the way package managers roughly do: digit
/// runs as numbers, other runs as text, `~` before anything.
pub fn version_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let (mut x, mut y) = (a.as_bytes(), b.as_bytes());
    loop {
        match (x.first(), y.first()) {
            (None, None) => return Ordering::Equal,
            (Some(b'~'), Some(b'~')) => {
                x = &x[1..];
                y = &y[1..];
                continue;
            }
            (Some(b'~'), _) => return Ordering::Less,
            (_, Some(b'~')) => return Ordering::Greater,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            _ => {}
        }
        let dx = x[0].is_ascii_digit();
        let dy = y[0].is_ascii_digit();
        let run = |s: &[u8], digit: bool| s.iter().take_while(|c| c.is_ascii_digit() == digit && **c != b'~').count();
        let (nx, ny) = (run(x, dx), run(y, dy));
        let o = match (dx, dy) {
            (true, true) => {
                let a = std::str::from_utf8(&x[..nx]).unwrap_or("0").trim_start_matches('0');
                let b = std::str::from_utf8(&y[..ny]).unwrap_or("0").trim_start_matches('0');
                a.len().cmp(&b.len()).then_with(|| a.cmp(b))
            }
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => x[..nx].cmp(&y[..ny]),
        };
        if o != Ordering::Equal {
            return o;
        }
        x = &x[nx..];
        y = &y[ny..];
    }
}

/// The language text is picked in: `it` from `it_IT.UTF-8`, with the
/// territory kept for catalogues that have `pt_BR`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lang {
    pub code: String,
    pub full: String,
}

impl Lang {
    pub fn new(locale: &str) -> Lang {
        let base = locale.split(['.', '@']).next().unwrap_or("").trim();
        let code: String = base.chars().take_while(|c| c.is_ascii_alphabetic()).collect::<String>().to_ascii_lowercase();
        let code = if code.len() < 2 || code == "c" || code == "posix" { "en".to_string() } else { code };
        Lang { full: base.replace('-', "_"), code }
    }

    /// How well an `xml:lang` value fits: `None` skips it; untranslated text
    /// (no value, `C`, English) is 1, the language 2, language and territory 3.
    pub fn score(&self, tag: Option<&str>) -> Option<u8> {
        let tag = match tag {
            None => return Some(1),
            Some(t) => t.trim(),
        };
        if tag.is_empty() || tag == "C" {
            return Some(1);
        }
        let t = tag.replace('-', "_");
        let code = t.split('_').next().unwrap_or("").to_ascii_lowercase();
        if !self.full.is_empty() && t.eq_ignore_ascii_case(&self.full) && t.contains('_') {
            return Some(3);
        }
        if code == self.code {
            return Some(2);
        }
        if code == "en" {
            return Some(1);
        }
        None
    }
}

/// The best of several translations of one field.
#[derive(Default, Clone, Debug)]
pub struct Pick {
    score: u8,
    pub value: String,
}

impl Pick {
    /// Keeps `value` when it fits better than what is kept (ties: the first).
    pub fn offer(&mut self, score: Option<u8>, value: &str) {
        if let Some(s) = score {
            if s > self.score && !value.trim().is_empty() {
                self.score = s;
                self.value = value.trim().to_string();
            }
        }
    }

    pub fn take(self) -> String {
        self.value
    }
}

/// OARS level names to numbers.
pub fn content_level(v: &str) -> u8 {
    match v.trim() {
        "mild" => 1,
        "moderate" => 2,
        "intense" => 3,
        _ => 0,
    }
}

/// Joins description blocks: paragraphs with a blank line, list items as
/// "• " lines.
#[derive(Default, Debug, Clone)]
pub struct Blocks {
    pub out: String,
    last_item: bool,
}

impl Blocks {
    pub fn para(&mut self, text: &str) {
        let t = squash(text);
        if t.is_empty() {
            return;
        }
        if !self.out.is_empty() {
            self.out.push_str("\n\n");
        }
        self.out.push_str(&t);
        self.last_item = false;
    }

    pub fn item(&mut self, text: &str) {
        let t = squash(text);
        if t.is_empty() {
            return;
        }
        if !self.out.is_empty() {
            self.out.push_str(if self.last_item { "\n" } else { "\n\n" });
        }
        self.out.push_str("• ");
        self.out.push_str(&t);
        self.last_item = true;
    }
}

/// Collapses runs of white space into one space.
pub fn squash(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for w in s.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
    }
    out
}

/// Parses a date (`2024-05-01`, `2024-05-01T10:00:00Z`) into Unix seconds.
pub fn parse_date(s: &str) -> i64 {
    let d = s.trim();
    let mut parts = d.get(..10).unwrap_or(d).split('-').map(|p| p.parse::<i64>().unwrap_or(0));
    let (y, m, day) = (parts.next().unwrap_or(0), parts.next().unwrap_or(1), parts.next().unwrap_or(1));
    if y < 1970 {
        return 0;
    }
    // Days from the civil date (Howard Hinnant's algorithm).
    let (y2, m2) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * m2 + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    (era * 146097 + doe - 719468) * 86400
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;

    #[test]
    fn compares_versions() {
        assert_eq!(version_cmp("2.10.38", "2.10.4"), Ordering::Greater);
        assert_eq!(version_cmp("1.0~rc1", "1.0"), Ordering::Less);
        assert_eq!(version_cmp("1.0-r1", "1.0-r1"), Ordering::Equal);
        assert_eq!(version_cmp("0.1.10", "0.1.9"), Ordering::Greater);
        assert_eq!(version_cmp("3.0", "3.0.1"), Ordering::Less);
    }

    #[test]
    fn scores_languages() {
        let it = Lang::new("it_IT.UTF-8");
        assert_eq!(it.code, "it");
        assert_eq!(it.score(None), Some(1));
        assert_eq!(it.score(Some("it")), Some(2));
        assert_eq!(it.score(Some("it_IT")), Some(3));
        assert_eq!(it.score(Some("de")), None);
        assert_eq!(it.score(Some("en_GB")), Some(1));
        let mut p = Pick::default();
        p.offer(it.score(None), "Image editor");
        p.offer(it.score(Some("de")), "Bildbearbeitung");
        p.offer(it.score(Some("it")), "Editor di immagini");
        assert_eq!(p.take(), "Editor di immagini");
        assert_eq!(Lang::new("C").code, "en");
    }

    #[test]
    fn dates() {
        assert_eq!(parse_date("1970-01-02"), 86400);
        assert_eq!(parse_date("2024-03-01"), 1709251200);
        assert_eq!(parse_date("garbage"), 0);
    }

    #[test]
    fn blocks() {
        let mut b = Blocks::default();
        b.para("  GIMP is\n an editor. ");
        b.item("Layers");
        b.item("Filters");
        b.para("End.");
        assert_eq!(b.out, "GIMP is an editor.\n\n• Layers\n• Filters\n\nEnd.");
    }
}
