//! DEP-11: AppStream as YAML, the form Debian and Ubuntu publish
//! (`Components-<arch>.yml.gz`).
//!
//! The YAML here is a small, regular subset (block mappings and sequences,
//! plain, quoted and block scalars, `[]` and `{}`), so a parser of that subset
//! is enough and keeps the store free of a YAML library. Documents are
//! separated by `---`; the first one is the header (`File: DEP-11`, `Origin`,
//! `MediaBaseUrl`).

use std::io::BufRead;

use super::{content_level, Blocks, Component, Icon, IconKind, Kind, Lang, Pick, Release, Shot};

/// A YAML node.
#[derive(Clone, Debug, PartialEq)]
pub enum Y {
    Str(String),
    Seq(Vec<Y>),
    Map(Vec<(String, Y)>),
}

static NONE: Y = Y::Seq(Vec::new());

impl Y {
    pub fn get(&self, k: &str) -> &Y {
        match self {
            Y::Map(v) => v.iter().find(|(key, _)| key == k).map(|(_, v)| v).unwrap_or(&NONE),
            _ => &NONE,
        }
    }

    pub fn str(&self) -> &str {
        match self {
            Y::Str(s) => s,
            _ => "",
        }
    }

    pub fn items(&self) -> &[Y] {
        match self {
            Y::Seq(v) => v,
            _ => &[],
        }
    }

    pub fn entries(&self) -> &[(String, Y)] {
        match self {
            Y::Map(v) => v,
            _ => &[],
        }
    }

    fn num(&self) -> u32 {
        self.str().trim().parse().unwrap_or(0)
    }
}

fn indent_of(l: &str) -> usize {
    l.len() - l.trim_start_matches(' ').len()
}

fn blank(l: &str) -> bool {
    let t = l.trim();
    t.is_empty() || t.starts_with('#')
}

struct P {
    lines: Vec<String>,
    i: usize,
}

impl P {
    fn skip_blank(&mut self) {
        while self.i < self.lines.len() && blank(&self.lines[self.i]) {
            self.i += 1;
        }
    }

    fn peek(&mut self) -> Option<(usize, &str)> {
        self.skip_blank();
        self.lines.get(self.i).map(|l| (indent_of(l), l.trim_start_matches(' ')))
    }

    fn node(&mut self, min: usize) -> Y {
        let Some((ind, t)) = self.peek() else { return Y::Str(String::new()) };
        if ind < min {
            return Y::Str(String::new());
        }
        if t == "-" || t.starts_with("- ") {
            self.seq(ind)
        } else if key_of(t).is_some() {
            self.map(ind)
        } else {
            let first = t.to_string();
            self.i += 1;
            self.scalar(&first, ind)
        }
    }

    fn seq(&mut self, ind: usize) -> Y {
        let mut out = Vec::new();
        while let Some((i, t)) = self.peek() {
            if i != ind || !(t == "-" || t.starts_with("- ")) {
                break;
            }
            let rest = t[1..].trim_start_matches(' ').to_string();
            if rest.is_empty() || rest.starts_with('#') {
                self.i += 1;
                out.push(self.node(ind + 1));
            } else {
                // `- key: value` starts a mapping at the item's column.
                let col = ind + (t.len() - rest.len());
                self.lines[self.i] = format!("{}{}", " ".repeat(col), rest);
                out.push(self.node(col));
            }
        }
        Y::Seq(out)
    }

    fn map(&mut self, ind: usize) -> Y {
        let mut out = Vec::new();
        while let Some((i, t)) = self.peek() {
            if i != ind || t.starts_with("- ") || t == "-" {
                break;
            }
            let Some((key, rest)) = key_of(t) else { break };
            let (key, rest) = (key.to_string(), rest.trim().to_string());
            self.i += 1;
            let value = if rest.is_empty() || rest.starts_with('#') {
                match self.peek() {
                    Some((n, _)) if n > ind => self.node(n),
                    Some((n, t2)) if n == ind && (t2.starts_with("- ") || t2 == "-") => self.seq(ind),
                    _ => Y::Str(String::new()),
                }
            } else if rest.starts_with('|') || rest.starts_with('>') {
                self.block(&rest, ind)
            } else {
                self.scalar(&rest, ind)
            };
            out.push((key, value));
        }
        Y::Map(out)
    }

    /// A plain, quoted or flow scalar starting with `first`; lines indented
    /// more than `ind` continue it.
    fn scalar(&mut self, first: &str, ind: usize) -> Y {
        let first = first.trim();
        if first == "[]" {
            return Y::Seq(Vec::new());
        }
        if first == "{}" {
            return Y::Map(Vec::new());
        }
        if first.starts_with('[') && first.ends_with(']') {
            return Y::Seq(first[1..first.len() - 1].split(',').map(|s| Y::Str(unquote(s.trim()))).filter(|y| !y.str().is_empty()).collect());
        }
        if first.starts_with('{') && first.ends_with('}') {
            let pairs = first[1..first.len() - 1].split(',').filter_map(|kv| key_of(kv.trim()).map(|(k, v)| (k.to_string(), Y::Str(unquote(v.trim())))));
            return Y::Map(pairs.collect());
        }
        let mut text = first.to_string();
        let quote = text.chars().next().filter(|c| *c == '\'' || *c == '"');
        if let Some(q) = quote {
            // A quoted scalar may span lines until its closing quote.
            while !closed(&text, q) && self.i < self.lines.len() {
                let l = self.lines[self.i].trim().to_string();
                self.i += 1;
                if l.is_empty() {
                    text.push('\n');
                } else {
                    if !text.ends_with('\n') {
                        text.push(' ');
                    }
                    text.push_str(&l);
                }
            }
            return Y::Str(unquote(&text));
        }
        // Plain: continuation lines fold into one.
        while self.i < self.lines.len() {
            let l = &self.lines[self.i];
            if l.trim().is_empty() {
                // A blank line inside a plain scalar is a line break, when more follows.
                let more = self.lines[self.i + 1..].iter().find(|l| !l.trim().is_empty()).is_some_and(|l| indent_of(l) > ind);
                if !more {
                    break;
                }
                text.push('\n');
                self.i += 1;
                continue;
            }
            if indent_of(l) <= ind {
                break;
            }
            let t = l.trim();
            if !text.ends_with('\n') {
                text.push(' ');
            }
            text.push_str(t);
            self.i += 1;
        }
        Y::Str(strip_comment(&text))
    }

    /// A block scalar (`|`, `|-`, `>`, `>-`, ...) under a key at `ind`.
    fn block(&mut self, header: &str, ind: usize) -> Y {
        let folded = header.starts_with('>');
        let keep = header.contains('+');
        let strip = header.contains('-');
        let mut raw: Vec<String> = Vec::new();
        let mut content: Option<usize> = None;
        while self.i < self.lines.len() {
            let l = &self.lines[self.i];
            if l.trim().is_empty() {
                raw.push(String::new());
                self.i += 1;
                continue;
            }
            let n = indent_of(l);
            if n <= ind {
                break;
            }
            let c = *content.get_or_insert(n);
            if n < c {
                break;
            }
            raw.push(l[c..].to_string());
            self.i += 1;
        }
        // Trailing blank lines belong to chomping.
        let mut trailing = 0;
        while raw.last().is_some_and(|l| l.is_empty()) {
            raw.pop();
            trailing += 1;
        }
        let mut out = String::new();
        if folded {
            let mut prev_text = false;
            for l in &raw {
                if l.is_empty() {
                    out.push('\n');
                    prev_text = false;
                } else if l.starts_with(' ') {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push('\n');
                    }
                    out.push_str(l);
                    out.push('\n');
                    prev_text = false;
                } else {
                    if prev_text {
                        out.push(' ');
                    }
                    out.push_str(l);
                    prev_text = true;
                }
            }
        } else {
            out = raw.join("\n");
        }
        if keep {
            out.push_str(&"\n".repeat(trailing + 1));
        } else if !strip && !out.is_empty() {
            out.push('\n');
        }
        Y::Str(out)
    }
}

fn closed(text: &str, q: char) -> bool {
    let body = &text[1..];
    if q == '\'' {
        // '' is an escaped quote.
        let mut chars = body.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\'' {
                if chars.peek() == Some(&'\'') {
                    chars.next();
                } else {
                    return true;
                }
            }
        }
        false
    } else {
        let mut esc = false;
        for c in body.chars() {
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                return true;
            }
        }
        false
    }
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') {
        return s[1..s.len() - 1].replace("''", "'");
    }
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        let mut out = String::new();
        let mut chars = s[1..s.len() - 1].chars();
        while let Some(c) = chars.next() {
            if c != '\\' {
                out.push(c);
                continue;
            }
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('/') => out.push('/'),
                Some('u') => {
                    let hex: String = chars.by_ref().take(4).collect();
                    if let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                        out.push(ch);
                    }
                }
                Some(o) => out.push(o),
                None => {}
            }
        }
        return out;
    }
    s.to_string()
}

fn strip_comment(s: &str) -> String {
    match s.find(" #") {
        Some(i) => s[..i].trim_end().to_string(),
        None => s.trim_end().to_string(),
    }
}

/// `key: rest` of a mapping line (the key may be quoted).
fn key_of(t: &str) -> Option<(&str, &str)> {
    if t.starts_with('\'') || t.starts_with('"') {
        let q = t.as_bytes()[0] as char;
        let end = t[1..].find(q)? + 1;
        let rest = t[end + 1..].strip_prefix(':')?;
        if !(rest.is_empty() || rest.starts_with(' ')) {
            return None;
        }
        return Some((&t[1..end], rest));
    }
    if t.starts_with('[') || t.starts_with('{') {
        return None;
    }
    let mut from = 0;
    while let Some(i) = t[from..].find(':') {
        let at = from + i;
        let after = &t[at + 1..];
        if after.is_empty() || after.starts_with(' ') {
            let key = t[..at].trim_end();
            return (!key.is_empty()).then_some((key, after));
        }
        from = at + 1;
    }
    None
}

/// Parses one YAML document (the lines between two `---`).
pub fn parse(text: &str) -> Y {
    let mut p = P { lines: text.lines().map(|l| l.replace('\t', "    ")).collect(), i: 0 };
    p.node(0)
}

/// AppStream description markup (`<p>`, `<ul>`, `<ol>`, `<li>`, `<em>`,
/// `<code>`) as plain text, as [`Component::description`] keeps it.
pub fn markup_to_text(markup: &str) -> String {
    use quick_xml::events::Event;
    let wrapped = format!("<d>{markup}</d>");
    let mut r = quick_xml::reader::Reader::from_str(&wrapped);
    r.config_mut().allow_dangling_amp = true;
    r.config_mut().check_end_names = false;
    let mut b = Blocks::default();
    let mut text = String::new();
    loop {
        match r.read_event() {
            Ok(Event::Start(e)) => {
                if matches!(e.local_name().as_ref(), b"p" | b"li") {
                    text.clear();
                }
            }
            Ok(Event::Text(t)) => text.push_str(&t.decode().unwrap_or_default()),
            Ok(Event::CData(t)) => text.push_str(&t.decode().unwrap_or_default()),
            Ok(Event::GeneralRef(rf)) => {
                if let Ok(Some(ch)) = rf.resolve_char_ref() {
                    text.push(ch);
                } else if let Ok(n) = rf.decode() {
                    text.push_str(quick_xml::escape::resolve_predefined_entity(&n).unwrap_or(""));
                }
            }
            Ok(Event::End(e)) => match e.local_name().as_ref() {
                b"p" => {
                    b.para(&text);
                    text.clear();
                }
                b"li" => {
                    b.item(&text);
                    text.clear();
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(_) => {
                // Not markup after all: keep it as one paragraph.
                return super::squash(markup);
            }
            _ => {}
        }
    }
    if b.out.is_empty() {
        super::squash(&text)
    } else {
        b.out
    }
}

/// The best translation of a `{lang: text}` map.
fn pick(y: &Y, lang: &Lang) -> String {
    let mut p = Pick::default();
    match y {
        Y::Str(s) => p.offer(Some(1), s),
        Y::Map(v) => {
            for (k, v) in v {
                p.offer(lang.score(Some(k.as_str())), v.str());
            }
        }
        _ => {}
    }
    p.take()
}

fn pick_desc(y: &Y, lang: &Lang) -> String {
    let raw = pick(y, lang);
    if raw.is_empty() {
        raw
    } else {
        markup_to_text(&raw)
    }
}

/// One component document as a [`Component`].
pub fn component(doc: &Y, lang: &Lang, origin: &str, media_base: &str) -> Option<Component> {
    let id = doc.get("ID").str().trim().to_string();
    if id.is_empty() {
        return None;
    }
    let mut c = Component {
        id,
        kind: Kind::parse(doc.get("Type").str()),
        pkgname: doc.get("Package").str().trim().to_string(),
        name: pick(doc.get("Name"), lang),
        summary: pick(doc.get("Summary"), lang),
        description: pick_desc(doc.get("Description"), lang),
        license: doc.get("ProjectLicense").str().trim().to_string(),
        homepage: doc.get("Url").get("homepage").str().trim().to_string(),
        origin: origin.to_string(),
        media_base: media_base.to_string(),
        ..Default::default()
    };
    if c.pkgname.is_empty() && doc.get("Bundles").items().iter().any(|b| matches!(b.get("type").str(), "flatpak" | "snap")) {
        return None;
    }
    c.developer = pick(doc.get("Developer").get("name"), lang);
    if c.developer.is_empty() {
        c.developer = pick(doc.get("DeveloperName"), lang);
    }
    c.categories = doc.get("Categories").items().iter().map(|y| y.str().trim().to_string()).filter(|s| !s.is_empty()).collect();
    // Keywords: the list of the best language.
    let mut best: Option<(u8, &Y)> = None;
    for (k, v) in doc.get("Keywords").entries() {
        if let Some(s) = lang.score(Some(k)) {
            if best.is_none_or(|(b, _)| s > b) {
                best = Some((s, v));
            }
        }
    }
    if let Some((_, v)) = best {
        c.keywords = v.items().iter().map(|y| y.str().trim().to_string()).filter(|s| !s.is_empty()).collect();
    }
    let icon = doc.get("Icon");
    if !icon.get("stock").str().is_empty() {
        c.icons.push(Icon { kind: IconKind::Stock, value: icon.get("stock").str().trim().to_string(), width: 0 });
    }
    for (kind, key, field) in [(IconKind::Cached, "cached", "name"), (IconKind::Remote, "remote", "url"), (IconKind::Local, "local", "name")] {
        for i in icon.get(key).items() {
            let v = i.get(field).str().trim();
            if !v.is_empty() {
                c.icons.push(Icon { kind, value: v.to_string(), width: i.get("width").num() });
            }
        }
    }
    for s in doc.get("Screenshots").items() {
        let src = s.get("source-image");
        let mut shot = Shot { caption: pick(s.get("caption"), lang), url: src.get("url").str().trim().to_string(), width: src.get("width").num(), height: src.get("height").num(), ..Default::default() };
        let mut have = 0;
        for t in s.get("thumbnails").items() {
            let w = t.get("width").num();
            let good = |w: u32| if (400..=900).contains(&w) { 3 } else if w > 900 { 2 } else if w > 0 { 1 } else { 0 };
            if good(w) > good(have) || (good(w) == good(have) && w > have && w <= 900) {
                have = w;
                shot.thumb = t.get("url").str().trim().to_string();
            }
        }
        if shot.url.is_empty() {
            shot.url = shot.thumb.clone();
        }
        if shot.url.is_empty() {
            continue;
        }
        if s.get("default").str() == "true" {
            c.screenshots.insert(0, shot);
        } else {
            c.screenshots.push(shot);
        }
    }
    for r in doc.get("Releases").items() {
        let mut rel = Release { version: r.get("version").str().trim().to_string(), ..Default::default() };
        rel.timestamp = r.get("unix-timestamp").str().trim().parse().unwrap_or(0);
        if rel.timestamp == 0 {
            rel.timestamp = super::parse_date(r.get("date").str());
        }
        rel.notes = pick_desc(r.get("description"), lang);
        if !rel.version.is_empty() {
            c.releases.push(rel);
        }
    }
    c.launchable = doc.get("Launchable").get("desktop-id").items().first().map(|y| y.str().trim().to_string()).unwrap_or_default();
    for (_, attrs) in doc.get("ContentRating").entries() {
        for (_, level) in attrs.entries() {
            c.content = c.content.max(content_level(level.str()));
        }
    }
    for (key, slot) in [("Requires", 0), ("Recommends", 1)] {
        for item in doc.get(key).items() {
            let m = item.get("memory").num();
            if m > 0 {
                if slot == 0 {
                    c.requires_memory = m;
                } else {
                    c.recommends_memory = m;
                }
            }
        }
    }
    c.lite_tier = doc.get("Custom").get("Lite::tier").str().trim().to_string();
    c.lite_icon = doc.get("Custom").get("Lite::icon").str().trim().to_string();
    if c.name.is_empty() {
        c.name = c.id.trim_end_matches(".desktop").rsplit('.').next().unwrap_or(&c.id).to_string();
    }
    Some(c)
}

/// Reads a DEP-11 file: the header's origin and media base, then each
/// component. Returns how many were read.
pub fn read<R: BufRead>(src: R, lang: &Lang, origin: &str, mut each: impl FnMut(Component)) -> Result<usize, String> {
    let mut origin = origin.to_string();
    let mut media = String::new();
    let mut doc = String::new();
    let mut n = 0;
    let mut first = true;
    let mut flush = |doc: &mut String, first: &mut bool, origin: &mut String, media: &mut String, n: &mut usize| {
        if doc.trim().is_empty() {
            doc.clear();
            return;
        }
        let y = parse(doc);
        doc.clear();
        if *first && y.get("File").str() == "DEP-11" {
            *first = false;
            if !y.get("Origin").str().is_empty() {
                *origin = y.get("Origin").str().trim().to_string();
            }
            *media = y.get("MediaBaseUrl").str().trim().to_string();
            return;
        }
        *first = false;
        if let Some(c) = component(&y, lang, origin, media) {
            *n += 1;
            each(c);
        }
    };
    for line in src.lines() {
        let line = line.map_err(|e| format!("YAML: {e}"))?;
        if line == "---" || line.starts_with("--- ") || line == "..." {
            flush(&mut doc, &mut first, &mut origin, &mut media, &mut n);
            continue;
        }
        doc.push_str(&line);
        doc.push('\n');
    }
    flush(&mut doc, &mut first, &mut origin, &mut media, &mut n);
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = r#"---
File: DEP-11
Version: '0.16'
Origin: debian-trixie-main
MediaBaseUrl: https://appstream.debian.org/media/pool
Architecture: amd64
---
Type: desktop-application
ID: org.gimp.GIMP
Package: gimp
Name:
  C: GNU Image Manipulation Program
  it: GNU Image Manipulation Program
Summary:
  C: Create images and edit photographs
  it: Crea immagini e modifica fotografie
Description:
  C: >-
    <p>GIMP is an advanced picture editor. You can use it to edit, enhance,
    and retouch photos &amp; scans.</p>

    <ul>
      <li>Layers</li>
      <li>Filters</li>
    </ul>
  it: '<p>GIMP è un editor di immagini avanzato, l''ideale.</p>'
Categories:
- Graphics
- 2DGraphics
Keywords:
  C:
  - photo
  it:
  - foto
  - immagine
Icon:
  cached:
  - name: gimp_gimp.png
    width: 64
    height: 64
  - name: gimp_gimp.png
    width: 128
    height: 128
  stock: gimp
Url:
  homepage: https://www.gimp.org/
Launchable:
  desktop-id:
  - gimp.desktop
Screenshots:
- default: true
  caption:
    C: Editing a photo
  thumbnails:
  - url: org/gimp/GIMP/abc/screenshot-1_224x126.png
    width: 224
    height: 126
  - url: org/gimp/GIMP/abc/screenshot-1_624x351.png
    width: 624
    height: 351
  source-image:
    url: org/gimp/GIMP/abc/screenshot-1_orig.png
    width: 1920
    height: 1080
Releases:
- version: 2.10.38
  type: stable
  unix-timestamp: 1714521600
  description:
    C: <p>Bug fixes.</p>
ContentRating:
  oars-1.1:
    violence-cartoon: none
    language-humor: moderate
ProjectLicense: GPL-3.0+
DeveloperName:
  C: The GIMP Team
Requires:
- memory: 1024
Custom:
  Lite::tier: mid
---
Type: addon
ID: gimp-help-it
Package: gimp-help-it
Name: {C: GIMP help}
Summary:
  C: "Help \"files\" for GIMP"
---
Type: desktop-application
ID: org.example.Flat
Name:
  C: Flat
Bundles:
- type: flatpak
  id: app/org.example.Flat/x86_64/stable
"#;

    #[test]
    fn parses_the_subset() {
        let y = parse("a: 1\nb:\n- x\n- y: 2\n  z: 3\nc: |\n  one\n  two\nd: >-\n  folded\n  line\n\n  next\ne: []\nf: 'it''s'\n");
        assert_eq!(y.get("a").str(), "1");
        assert_eq!(y.get("b").items()[0].str(), "x");
        assert_eq!(y.get("b").items()[1].get("z").str(), "3");
        assert_eq!(y.get("c").str(), "one\ntwo\n");
        assert_eq!(y.get("d").str(), "folded line\nnext");
        assert!(y.get("e").items().is_empty());
        assert_eq!(y.get("f").str(), "it's");
    }

    #[test]
    fn reads_dep11() {
        let it = Lang::new("it_IT.UTF-8");
        let mut v = Vec::new();
        let n = read(DOC.as_bytes(), &it, "x", |c| v.push(c)).unwrap();
        assert_eq!(n, 2, "the Flatpak entry has no package");
        let g = &v[0];
        assert_eq!(g.origin, "debian-trixie-main");
        assert_eq!(g.pkgname, "gimp");
        assert_eq!(g.summary, "Crea immagini e modifica fotografie");
        assert_eq!(g.description, "GIMP è un editor di immagini avanzato, l'ideale.");
        assert_eq!(g.keywords, vec!["foto", "immagine"]);
        assert_eq!(g.categories, vec!["Graphics", "2DGraphics"]);
        assert_eq!(g.icons.len(), 3);
        assert_eq!(g.best_icon(64).unwrap().value, "gimp_gimp.png");
        assert_eq!(g.screenshots[0].thumb, "org/gimp/GIMP/abc/screenshot-1_624x351.png");
        assert_eq!(g.media_url(&g.screenshots[0].url), "https://appstream.debian.org/media/pool/org/gimp/GIMP/abc/screenshot-1_orig.png");
        assert_eq!(g.releases[0].version, "2.10.38");
        assert_eq!(g.releases[0].notes, "Bug fixes.");
        assert_eq!(g.content, 2);
        assert_eq!(g.requires_memory, 1024);
        assert_eq!(g.lite_tier, "mid");
        assert_eq!(g.developer, "The GIMP Team");
        assert_eq!(g.launchable, "gimp.desktop");
        let en = Lang::new("en");
        let mut v = Vec::new();
        read(DOC.as_bytes(), &en, "x", |c| v.push(c)).unwrap();
        assert_eq!(v[0].description, "GIMP is an advanced picture editor. You can use it to edit, enhance, and retouch photos & scans.\n\n• Layers\n• Filters");
        assert_eq!(v[1].summary, "Help \"files\" for GIMP");
        assert_eq!(v[1].kind, Kind::Addon);
    }
}
