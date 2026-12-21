//! AppStream XML: collections (`<components origin="...">`) and metainfo
//! files (`<component>`, or the older `<application>`), read as a stream so a
//! catalogue of thousands of components never sits in memory as a tree.

use std::collections::HashMap;
use std::io::BufRead;

use quick_xml::events::{BytesStart, Event};
use quick_xml::reader::Reader;

use super::{content_level, Blocks, Component, Icon, IconKind, Kind, Lang, Pick, Release, Shot};

/// Offset of the second slot per depth in `langs` (an attribute the end tag needs).
const EXTRA: usize = 1 << 16;

fn attr(e: &BytesStart, name: &str) -> Option<String> {
    e.attributes().flatten().find(|a| a.key.as_ref() == name.as_bytes()).and_then(|a| a.normalized_value(quick_xml::XmlVersion::Implicit1_0).ok().map(|v| v.into_owned()))
}

fn lang_of(e: &BytesStart) -> Option<String> {
    attr(e, "xml:lang")
}

/// Description text kept per language tag until the component ends.
#[derive(Default)]
struct Desc {
    by_lang: Vec<(Option<String>, Blocks)>,
    /// The `xml:lang` of the `<description>` element itself.
    lang: Option<String>,
}

impl Desc {
    fn blocks(&mut self, tag: Option<String>) -> &mut Blocks {
        let tag = tag.or_else(|| self.lang.clone());
        if let Some(i) = self.by_lang.iter().position(|(t, _)| *t == tag) {
            return &mut self.by_lang[i].1;
        }
        self.by_lang.push((tag, Blocks::default()));
        &mut self.by_lang.last_mut().unwrap().1
    }

    fn best(self, lang: &Lang) -> String {
        let mut p = Pick::default();
        for (tag, b) in &self.by_lang {
            p.offer(lang.score(tag.as_deref()), &b.out);
        }
        p.take()
    }
}

#[derive(Default)]
struct Builder {
    c: Component,
    name: Pick,
    summary: Pick,
    developer: Pick,
    desc: Desc,
    keywords: Vec<(Option<u8>, String)>,
    flatpak_only: bool,
    shot: Option<(Shot, Pick, u32, bool)>,
    release: Option<(Release, Desc)>,
    content_attr: String,
    custom_key: String,
    memory_in: &'static str,
}

impl Builder {
    fn finish(mut self, lang: &Lang) -> Option<Component> {
        self.c.name = self.name.take();
        self.c.summary = self.summary.take();
        self.c.developer = self.developer.take();
        self.c.description = self.desc.best(lang);
        let best = self.keywords.iter().filter_map(|(s, _)| *s).max();
        self.c.keywords = self.keywords.into_iter().filter(|(s, _)| *s == best && best.is_some()).map(|(_, k)| k).collect();
        if self.c.id.is_empty() || (self.flatpak_only && self.c.pkgname.is_empty()) {
            return None;
        }
        if self.c.name.is_empty() {
            self.c.name = self.c.id.trim_end_matches(".desktop").rsplit('.').next().unwrap_or(&self.c.id).to_string();
        }
        Some(self.c)
    }
}

/// Reads every component of an AppStream XML document, calling `each` with it.
/// `origin` names the catalogue when the document does not (metainfo files).
/// Returns how many components were read.
pub fn read<R: BufRead>(src: R, lang: &Lang, origin: &str, mut each: impl FnMut(Component)) -> Result<usize, String> {
    let mut r = Reader::from_reader(src);
    {
        let cfg = r.config_mut();
        cfg.trim_text(false);
        cfg.check_end_names = false;
        cfg.allow_dangling_amp = true;
        cfg.allow_unmatched_ends = true;
    }
    let mut buf = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let mut text = String::new();
    let mut cur: Option<Builder> = None;
    let mut origin = origin.to_string();
    let mut media_base = String::new();
    let mut n = 0;
    // The xml:lang of open elements that carry text, by depth.
    let mut langs: HashMap<usize, Option<String>> = HashMap::new();
    loop {
        buf.clear();
        let ev = r.read_event_into(&mut buf).map_err(|e| format!("XML: {e}"))?;
        match ev {
            Event::Start(ref e) | Event::Empty(ref e) => {
                let empty = matches!(ev, Event::Empty(_));
                let name = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                let parent = stack.last().map(String::as_str).unwrap_or("");
                match name.as_str() {
                    "components" => {
                        if let Some(o) = attr(e, "origin") {
                            origin = o;
                        }
                        media_base = attr(e, "media_baseurl").unwrap_or_default();
                    }
                    "component" | "application" if parent != "provides" && parent != "requires" && parent != "recommends" && parent != "supports" && parent != "extends" => {
                        let mut b = Builder::default();
                        b.c.kind = Kind::parse(&attr(e, "type").unwrap_or_default());
                        b.c.origin = origin.clone();
                        b.c.media_base = media_base.clone();
                        cur = Some(b);
                    }
                    _ => {}
                }
                if let Some(b) = cur.as_mut() {
                    match name.as_str() {
                        "description" => {
                            if parent == "release" {
                                if let Some((_, d)) = b.release.as_mut() {
                                    d.lang = lang_of(e);
                                }
                            } else if parent == "component" || parent == "application" {
                                b.desc.lang = lang_of(e);
                            }
                        }
                        "screenshot" => {
                            let default = attr(e, "type").as_deref() == Some("default");
                            b.shot = Some((Shot::default(), Pick::default(), 0, default));
                        }
                        "release" => {
                            let mut rel = Release { version: attr(e, "version").unwrap_or_default(), ..Default::default() };
                            rel.timestamp = attr(e, "timestamp").and_then(|t| t.trim().parse().ok()).unwrap_or(0);
                            if rel.timestamp == 0 {
                                rel.timestamp = attr(e, "date").map(|d| super::parse_date(&d)).unwrap_or(0);
                            }
                            if empty {
                                b.c.releases.push(rel);
                            } else {
                                b.release = Some((rel, Desc::default()));
                            }
                        }
                        "bundle" => {
                            if attr(e, "type").is_some_and(|t| t == "flatpak" || t == "snap") {
                                b.flatpak_only = true;
                            }
                        }
                        "content_attribute" => b.content_attr = attr(e, "id").unwrap_or_default(),
                        "requires" => b.memory_in = "requires",
                        "recommends" => b.memory_in = "recommends",
                        "value" => b.custom_key = attr(e, "key").unwrap_or_default(),
                        _ => {}
                    }
                }
                if !empty {
                    // Remember attributes the text needs at the end tag.
                    let depth = stack.len();
                    langs.insert(depth, lang_of(e));
                    if let Some(b) = cur.as_mut() {
                        match name.as_str() {
                            "icon" => {
                                let kind = match attr(e, "type").as_deref() {
                                    Some("cached") => IconKind::Cached,
                                    Some("remote") => IconKind::Remote,
                                    Some("local") => IconKind::Local,
                                    _ => IconKind::Stock,
                                };
                                let width = attr(e, "width").and_then(|w| w.parse().ok()).unwrap_or(0);
                                b.c.icons.push(Icon { kind, value: String::new(), width });
                            }
                            "image" if b.shot.is_some() => {
                                let w: u32 = attr(e, "width").and_then(|v| v.parse().ok()).unwrap_or(0);
                                let h: u32 = attr(e, "height").and_then(|v| v.parse().ok()).unwrap_or(0);
                                let source = attr(e, "type").as_deref() != Some("thumbnail");
                                // Kept for the end tag, beside the element's language.
                                langs.insert(depth + EXTRA, Some(format!("{}|{}|{}", source as u8, w, h)));
                            }
                            "url" => {
                                langs.insert(depth + EXTRA, attr(e, "type"));
                            }
                            "launchable" => {
                                langs.insert(depth + EXTRA, attr(e, "type"));
                            }
                            _ => {}
                        }
                    }
                    if name != "em" && name != "code" {
                        text.clear();
                    }
                    stack.push(name);
                } else if name == "component" || name == "application" {
                    if let Some(b) = cur.take() {
                        if let Some(c) = b.finish(lang) {
                            n += 1;
                            each(c);
                        }
                    }
                }
            }
            Event::Text(t) => {
                if cur.is_some() {
                    text.push_str(&t.decode().map_err(|e| format!("XML: {e}"))?);
                }
            }
            Event::CData(t) => {
                if cur.is_some() {
                    text.push_str(&t.decode().map_err(|e| format!("XML: {e}"))?);
                }
            }
            Event::GeneralRef(rf) => {
                if cur.is_some() {
                    if let Ok(Some(ch)) = rf.resolve_char_ref() {
                        text.push(ch);
                    } else if let Ok(name) = rf.decode() {
                        text.push_str(quick_xml::escape::resolve_predefined_entity(&name).unwrap_or(""));
                    }
                }
            }
            Event::End(_) => {
                let Some(name) = stack.pop() else { continue };
                let depth = stack.len();
                let parent = stack.last().map(String::as_str).unwrap_or("");
                let tag = langs.remove(&depth).flatten();
                let extra = langs.remove(&(depth + EXTRA)).flatten();
                if name == "component" || name == "application" {
                    if let Some(b) = cur.take() {
                        if let Some(c) = b.finish(lang) {
                            n += 1;
                            each(c);
                        }
                    }
                    text.clear();
                    continue;
                }
                let Some(b) = cur.as_mut() else {
                    text.clear();
                    continue;
                };
                let in_component = parent == "component" || parent == "application";
                match name.as_str() {
                    "id" if in_component => b.c.id = text.trim().to_string(),
                    "pkgname" if in_component && b.c.pkgname.is_empty() => b.c.pkgname = text.trim().to_string(),
                    "name" if in_component => b.name.offer(lang.score(tag.as_deref()), &text),
                    "name" if parent == "developer" => b.developer.offer(lang.score(tag.as_deref()), &text),
                    "summary" if in_component => b.summary.offer(lang.score(tag.as_deref()), &text),
                    "developer_name" if in_component => b.developer.offer(lang.score(tag.as_deref()), &text),
                    "project_license" if in_component => b.c.license = text.trim().to_string(),
                    "url" if in_component && extra.as_deref() == Some("homepage") => b.c.homepage = text.trim().to_string(),
                    "category" if parent == "categories" => {
                        let c = text.trim();
                        if !c.is_empty() && !b.c.categories.iter().any(|x| x == c) {
                            b.c.categories.push(c.to_string());
                        }
                    }
                    "keyword" if parent == "keywords" => {
                        // The keywords element or the keyword itself carries the language.
                        let t = tag.clone().or_else(|| langs.get(&depth.saturating_sub(1)).cloned().flatten());
                        let k = text.trim();
                        if !k.is_empty() {
                            b.keywords.push((lang.score(t.as_deref()), k.to_string()));
                        }
                    }
                    "icon" if in_component => {
                        if let Some(i) = b.c.icons.last_mut() {
                            i.value = text.trim().to_string();
                            if i.value.is_empty() {
                                b.c.icons.pop();
                            }
                        }
                    }
                    "p" | "li" => {
                        let item = name == "li";
                        let in_release = stack.iter().any(|s| s == "release");
                        let target = if in_release { b.release.as_mut().map(|(_, d)| d) } else { Some(&mut b.desc) };
                        if let Some(d) = target {
                            let blocks = d.blocks(tag.clone());
                            if item {
                                blocks.item(&text);
                            } else {
                                blocks.para(&text);
                            }
                        }
                        text.clear();
                    }
                    "em" | "code" => {
                        // Inline: the text stays for the paragraph around it.
                        continue;
                    }
                    "caption" if parent == "screenshot" => {
                        if let Some((_, cap, _, _)) = b.shot.as_mut() {
                            cap.offer(lang.score(tag.as_deref()), &text);
                        }
                    }
                    "image" if parent == "screenshot" => {
                        if let Some((shot, _, best_thumb, _)) = b.shot.as_mut() {
                            let url = text.trim().to_string();
                            let mut it = extra.as_deref().unwrap_or("1|0|0").split('|');
                            let source = it.next() == Some("1");
                            let w: u32 = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                            let h: u32 = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                            // Images of another language are skipped.
                            if lang.score(tag.as_deref()).is_some() && !url.is_empty() {
                                if source {
                                    if shot.url.is_empty() {
                                        shot.url = url;
                                        shot.width = w;
                                        shot.height = h;
                                    }
                                } else if thumb_better(*best_thumb, w) {
                                    *best_thumb = w;
                                    shot.thumb = url;
                                    if shot.width == 0 {
                                        shot.width = w;
                                        shot.height = h;
                                    }
                                }
                            }
                        }
                    }
                    "screenshot" => {
                        if let Some((mut shot, cap, _, default)) = b.shot.take() {
                            if shot.url.is_empty() && !text.trim().is_empty() {
                                shot.url = text.trim().to_string();
                            }
                            shot.caption = cap.take();
                            if shot.url.is_empty() && !shot.thumb.is_empty() {
                                shot.url = shot.thumb.clone();
                            }
                            if !shot.url.is_empty() {
                                if default {
                                    b.c.screenshots.insert(0, shot);
                                } else {
                                    b.c.screenshots.push(shot);
                                }
                            }
                        }
                    }
                    "release" => {
                        if let Some((mut rel, d)) = b.release.take() {
                            rel.notes = d.best(lang);
                            b.c.releases.push(rel);
                        }
                    }
                    "launchable" if b.c.launchable.is_empty() && extra.as_deref() == Some("desktop-id") => b.c.launchable = text.trim().to_string(),
                    "content_attribute" => {
                        b.c.content = b.c.content.max(content_level(&text));
                    }
                    "memory" if parent == "requires" || parent == "recommends" => {
                        let mib: u32 = text.trim().parse().unwrap_or(0);
                        if b.memory_in == "requires" {
                            b.c.requires_memory = mib;
                        } else {
                            b.c.recommends_memory = mib;
                        }
                    }
                    "value" if parent == "custom" || parent == "metadata" => match b.custom_key.as_str() {
                        "Lite::tier" => b.c.lite_tier = text.trim().to_string(),
                        "Lite::icon" => b.c.lite_icon = text.trim().to_string(),
                        _ => {}
                    },
                    _ => {}
                }
                text.clear();
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(n)
}

/// A thumbnail about 400-800 px wide suits the store's strip.
fn thumb_better(have: u32, w: u32) -> bool {
    let score = |w: u32| if w == 0 { 0 } else if (400..=900).contains(&w) { 3 } else if w > 900 { 2 } else { 1 };
    score(w) > score(have) || (score(w) == score(have) && w > have && w <= 900)
}

/// Every component of a document in memory (tests, metainfo files).
pub fn read_all(text: &str, lang: &Lang, origin: &str) -> Result<Vec<Component>, String> {
    let mut v = Vec::new();
    read(text.as_bytes(), lang, origin, |c| v.push(c))?;
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIMP: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<components version="0.16" origin="fedora" media_baseurl="https://dl.fedoraproject.org/media">
  <component type="desktop-application">
    <id>org.gimp.GIMP</id>
    <pkgname>gimp</pkgname>
    <name>GNU Image Manipulation Program</name>
    <name xml:lang="it">GNU Image Manipulation Program</name>
    <summary>Create images and edit photographs</summary>
    <summary xml:lang="it">Crea immagini e modifica fotografie</summary>
    <summary xml:lang="de">Bilder erstellen und Fotos bearbeiten</summary>
    <description>
      <p>GIMP is an advanced picture editor &amp; more.</p>
      <ul><li>Layers</li><li>Filters with <em>preview</em></li></ul>
    </description>
    <description xml:lang="it"><p>GIMP è un editor di immagini avanzato.</p></description>
    <developer id="org.gimp"><name>The GIMP Team</name></developer>
    <project_license>GPL-3.0+</project_license>
    <url type="homepage">https://www.gimp.org/</url>
    <url type="bugtracker">https://gitlab.gnome.org/GNOME/gimp/issues</url>
    <categories><category>Graphics</category><category>2DGraphics</category></categories>
    <keywords><keyword>photo</keyword><keyword xml:lang="it">foto</keyword></keywords>
    <icon type="stock">gimp</icon>
    <icon type="cached" width="64" height="64">gimp_gimp.png</icon>
    <icon type="cached" width="128" height="128">gimp_gimp.png</icon>
    <screenshots>
      <screenshot>
        <image type="source" width="1600" height="900">org.gimp.GIMP/a/source.png</image>
      </screenshot>
      <screenshot type="default">
        <caption>Editing a photo</caption>
        <caption xml:lang="it">Modifica di una foto</caption>
        <image type="source" width="1920" height="1080">https://www.gimp.org/shot.png</image>
        <image type="thumbnail" width="224" height="126">https://www.gimp.org/shot-224.png</image>
        <image type="thumbnail" width="624" height="351">https://www.gimp.org/shot-624.png</image>
      </screenshot>
    </screenshots>
    <releases>
      <release version="2.10.38" timestamp="1714521600">
        <description><p>Bug fixes.</p></description>
      </release>
      <release version="3.0.0" date="2025-03-16"/>
    </releases>
    <launchable type="desktop-id">gimp.desktop</launchable>
    <content_rating type="oars-1.1"><content_attribute id="violence-cartoon">mild</content_attribute></content_rating>
    <requires><memory>1024</memory></requires>
    <custom><value key="Lite::tier">mid</value></custom>
  </component>
  <component type="desktop-application">
    <id>org.example.Flat</id>
    <name>Flat only</name>
    <bundle type="flatpak">app/org.example.Flat/x86_64/stable</bundle>
  </component>
  <component type="addon"><id>gimp-help</id><pkgname>gimp-help-en</pkgname><name>Help</name></component>
</components>"#;

    #[test]
    fn reads_a_collection() {
        let it = Lang::new("it_IT.UTF-8");
        let v = read_all(GIMP, &it, "x").unwrap();
        assert_eq!(v.len(), 2, "the Flatpak-only entry is skipped");
        let g = &v[0];
        assert_eq!(g.id, "org.gimp.GIMP");
        assert_eq!(g.pkgname, "gimp");
        assert_eq!(g.origin, "fedora");
        assert_eq!(g.summary, "Crea immagini e modifica fotografie");
        assert_eq!(g.description, "GIMP è un editor di immagini avanzato.");
        assert_eq!(g.developer, "The GIMP Team");
        assert_eq!(g.homepage, "https://www.gimp.org/");
        assert_eq!(g.categories, vec!["Graphics", "2DGraphics"]);
        assert_eq!(g.keywords, vec!["foto"]);
        assert_eq!(g.icons.len(), 3);
        assert_eq!(g.best_icon(64).unwrap().width, 64);
        assert_eq!(g.screenshots.len(), 2);
        assert_eq!(g.screenshots[0].caption, "Modifica di una foto");
        assert_eq!(g.screenshots[0].thumb, "https://www.gimp.org/shot-624.png");
        assert_eq!(g.media_url(&g.screenshots[1].url), "https://dl.fedoraproject.org/media/org.gimp.GIMP/a/source.png");
        assert_eq!(g.releases.len(), 2);
        assert_eq!(g.latest().unwrap().version, "3.0.0");
        assert_eq!(g.releases[0].notes, "Bug fixes.");
        assert_eq!(g.launchable, "gimp.desktop");
        assert_eq!(g.content, 1);
        assert_eq!(g.requires_memory, 1024);
        assert_eq!(g.lite_tier, "mid");
        assert_eq!(v[1].kind, Kind::Addon);

        let en = Lang::new("en_US.UTF-8");
        let g = &read_all(GIMP, &en, "x").unwrap()[0];
        assert_eq!(g.description, "GIMP is an advanced picture editor & more.\n\n• Layers\n• Filters with preview");
        assert_eq!(g.keywords, vec!["photo"]);
    }

    #[test]
    fn reads_metainfo_with_translated_paragraphs() {
        let doc = r#"<?xml version="1.0"?>
<component type="desktop-application">
  <id>lite-notes.desktop</id>
  <name>Notes</name><name xml:lang="it">Note</name>
  <summary>Write things down</summary>
  <description>
    <p>Markdown notes.</p><p xml:lang="it">Note in markdown.</p>
    <ul><li>Search</li><li xml:lang="it">Ricerca</li></ul>
  </description>
  <custom><value key="Lite::icon">apps/notes</value></custom>
</component>"#;
        let it = Lang::new("it");
        let c = &read_all(doc, &it, "metainfo").unwrap()[0];
        assert_eq!(c.name, "Note");
        assert_eq!(c.description, "Note in markdown.\n\n• Ricerca");
        assert_eq!(c.lite_icon, "apps/notes");
        assert_eq!(c.origin, "metainfo");
    }
}
