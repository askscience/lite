//! Feed parsing: RSS 2.0, RSS 1.0 (RDF), Atom and JSON Feed, with the
//! podcast (iTunes), Media RSS, Dublin Core and `content:encoded` extensions.
//!
//! Pure Rust on `roxmltree` (already in the workspace) and `serde_json`;
//! malformed feeds from the wild are repaired where that is cheap (HTML
//! entities, stray ampersands, legacy encodings).

use chrono::{DateTime, NaiveDate, NaiveDateTime, TimeZone, Utc};
use serde_json::Value as Json;

use crate::html;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Enclosure {
    pub url: String,
    pub mime: String,
    pub length: i64,
}

#[derive(Debug, Clone, Default)]
pub struct ParsedItem {
    pub guid: String,
    pub url: String,
    pub title: String,
    pub author: String,
    /// HTML (or text) summary.
    pub summary: String,
    /// Full HTML content when the feed carries it.
    pub content: String,
    pub published: Option<DateTime<Utc>>,
    pub image: String,
    pub enclosure: Option<Enclosure>,
    pub duration: i64,
    /// `<itunes:explicit>` says yes (hidden on a child's account).
    pub explicit: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ParsedFeed {
    pub title: String,
    pub site_url: String,
    pub description: String,
    pub icon: String,
    pub language: String,
    /// The channel's `<itunes:explicit>` says yes.
    pub explicit: bool,
    pub items: Vec<ParsedItem>,
}

/// `<itunes:explicit>`: `yes`, `true` or `explicit`.
fn says_explicit(text: &str) -> bool {
    matches!(text.trim().to_ascii_lowercase().as_str(), "yes" | "true" | "explicit")
}

/// A child's account (family settings) gets no explicit episodes, and no
/// items at all from a feed marked explicit.
pub fn drop_explicit(feed: &mut ParsedFeed, child: bool) {
    if !child {
        return;
    }
    if feed.explicit {
        feed.items.clear();
    } else {
        feed.items.retain(|i| !i.explicit);
    }
}

impl ParsedFeed {
    /// A podcast: most items carry an audio or video enclosure.
    pub fn is_podcast(&self) -> bool {
        let media = self.items.iter().filter(|i| i.enclosure.as_ref().is_some_and(|e| is_media(&e.mime, &e.url))).count();
        !self.items.is_empty() && media * 2 >= self.items.len()
    }
}

/// Audio or video, by MIME type or file extension.
pub fn is_media(mime: &str, url: &str) -> bool {
    let m = mime.to_ascii_lowercase();
    if m.starts_with("audio/") || m.starts_with("video/") {
        return true;
    }
    let path = url.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
    [".mp3", ".m4a", ".aac", ".ogg", ".oga", ".opus", ".flac", ".wav", ".mp4", ".m4v", ".webm", ".mov"]
        .iter()
        .any(|e| path.ends_with(e))
}

/// Decode feed bytes to text: BOM, `Content-Type` charset, then the XML
/// declaration's encoding; UTF-8 otherwise.
pub fn decode(bytes: &[u8], content_type: Option<&str>) -> String {
    if let Some((enc, bom_len)) = encoding_rs::Encoding::for_bom(bytes) {
        return enc.decode_without_bom_handling(&bytes[bom_len..]).0.into_owned();
    }
    let mut label: Option<String> = content_type
        .and_then(|ct| ct.split(';').find_map(|p| p.trim().strip_prefix("charset=").map(|c| c.trim_matches('"').to_string())));
    if label.is_none() {
        let head = String::from_utf8_lossy(&bytes[..bytes.len().min(256)]).to_string();
        if let Some(pos) = head.find("encoding=") {
            let rest = &head[pos + 9..];
            let q = rest.chars().next().unwrap_or('"');
            if q == '"' || q == '\'' {
                label = rest[1..].split(q).next().map(str::to_string);
            }
        }
    }
    let enc = label
        .and_then(|l| encoding_rs::Encoding::for_label(l.trim().as_bytes()))
        .unwrap_or(encoding_rs::UTF_8);
    enc.decode_without_bom_handling(bytes).0.into_owned()
}

/// Does this text look like a feed (rather than an HTML page)?
pub fn looks_like_feed(text: &str) -> bool {
    let head: String = text.trim_start().chars().take(2048).collect::<String>().to_ascii_lowercase();
    if head.starts_with('{') {
        return head.contains("jsonfeed.org");
    }
    (head.contains("<rss") || head.contains("<feed") || head.contains("<rdf:rdf") || head.contains("<rdf ")) && !head.contains("<html")
}

/// Parse a feed document. `base` (the feed's URL) resolves relative links.
pub fn parse(text: &str, base: &str) -> Result<ParsedFeed, String> {
    let trimmed = text.trim_start_matches('\u{feff}').trim_start();
    let mut feed = if trimmed.starts_with('{') {
        parse_json(trimmed)?
    } else {
        parse_xml(trimmed)?
    };
    drop_explicit(&mut feed, lite_compat::services::is_family_child());
    let base_url = url::Url::parse(base).ok();
    let site_base = html::absolute_url(&feed.site_url, base_url.as_ref()).unwrap_or_default();
    feed.site_url = site_base.clone();
    let item_base = url::Url::parse(if site_base.is_empty() { base } else { &site_base }).ok().or(base_url.clone());
    feed.icon = html::absolute_url(&feed.icon, base_url.as_ref()).unwrap_or_default();
    feed.title = html::inline_text(&feed.title);
    feed.description = html::inline_text(&feed.description);
    for it in &mut feed.items {
        it.url = html::absolute_url(&it.url, item_base.as_ref()).unwrap_or_default();
        it.title = html::inline_text(&it.title);
        it.author = html::inline_text(&it.author);
        it.image = html::absolute_url(&it.image, item_base.as_ref()).unwrap_or_default();
        if let Some(e) = &mut it.enclosure {
            match html::absolute_url(&e.url, item_base.as_ref()) {
                Some(u) => e.url = u,
                None => it.enclosure = None,
            }
        }
        if it.image.is_empty() {
            let body = if it.content.is_empty() { &it.summary } else { &it.content };
            it.image = html::first_image(body, it.url.as_str().into()).unwrap_or_default();
        }
        if it.guid.trim().is_empty() {
            it.guid = if !it.url.is_empty() {
                it.url.clone()
            } else if let Some(e) = &it.enclosure {
                e.url.clone()
            } else {
                format!("h:{:016x}", fnv(&format!("{}|{}", it.title, it.summary)))
            };
        }
        if it.title.is_empty() {
            let text = html::to_text(if it.summary.is_empty() { &it.content } else { &it.summary });
            it.title = html::truncate(text.lines().next().unwrap_or(""), 90);
        }
    }
    // One entry per guid (some feeds repeat items).
    let mut seen = std::collections::HashSet::new();
    feed.items.retain(|i| seen.insert(i.guid.clone()));
    Ok(feed)
}

pub fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/* ── XML ────────────────────────────────────────────────────── */

fn parse_xml(text: &str) -> Result<ParsedFeed, String> {
    let fixed = html::fix_xml_entities(text);
    let opts = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let doc = roxmltree::Document::parse_with_options(&fixed, opts).map_err(|e| format!("not a valid feed: {e}"))?;
    let root = doc.root_element();
    match root.tag_name().name().to_ascii_lowercase().as_str() {
        "rss" => {
            let channel = child(root, "channel").ok_or("RSS feed without a channel")?;
            Ok(parse_rss_channel(channel, channel.children().filter(|n| is(n, "item")).collect()))
        }
        "rdf" => {
            let channel = child(root, "channel").ok_or("RDF feed without a channel")?;
            Ok(parse_rss_channel(channel, root.children().filter(|n| is(n, "item")).collect()))
        }
        "feed" => Ok(parse_atom(root)),
        other => Err(format!("unknown feed format <{other}>")),
    }
}

fn is(n: &roxmltree::Node, name: &str) -> bool {
    n.is_element() && n.tag_name().name().eq_ignore_ascii_case(name)
}

fn child<'a, 'i>(n: roxmltree::Node<'a, 'i>, name: &str) -> Option<roxmltree::Node<'a, 'i>> {
    n.children().find(|c| is(c, name))
}

fn ns_is(n: &roxmltree::Node, needle: &str) -> bool {
    n.tag_name().namespace().is_some_and(|ns| ns.contains(needle))
}

/// Text content of a node, all descendants included (CDATA too).
fn text_of(n: roxmltree::Node) -> String {
    let mut out = String::new();
    for d in n.descendants() {
        if d.is_text() {
            out.push_str(d.text().unwrap_or(""));
        }
    }
    out.trim().to_string()
}

fn child_text(n: roxmltree::Node, name: &str) -> String {
    child(n, name).map(text_of).unwrap_or_default()
}

fn parse_rss_channel(channel: roxmltree::Node, items: Vec<roxmltree::Node>) -> ParsedFeed {
    let mut feed = ParsedFeed {
        title: child_text(channel, "title"),
        description: child_text(channel, "description"),
        language: child_text(channel, "language"),
        ..Default::default()
    };
    for c in channel.children().filter(|c| c.is_element()) {
        let name = c.tag_name().name();
        if name == "link" && !ns_is(&c, "Atom") && feed.site_url.is_empty() {
            feed.site_url = text_of(c);
        } else if name == "image" {
            if let Some(href) = c.attribute("href") {
                feed.icon = href.to_string();
            } else if feed.icon.is_empty() {
                feed.icon = child_text(c, "url");
            }
        } else if name == "summary" && feed.description.is_empty() {
            feed.description = text_of(c);
        } else if name == "explicit" {
            feed.explicit = says_explicit(&text_of(c));
        }
    }
    if feed.site_url.is_empty() {
        if let Some(l) = channel.children().find(|c| is(c, "link") && c.attribute("rel") == Some("alternate")) {
            feed.site_url = l.attribute("href").unwrap_or("").to_string();
        }
    }
    feed.items = items.into_iter().map(parse_rss_item).collect();
    feed
}

fn parse_rss_item(item: roxmltree::Node) -> ParsedItem {
    let mut it = ParsedItem::default();
    let mut date_text = String::new();
    let mut media_thumb = String::new();
    for c in item.children().filter(|c| c.is_element()) {
        let name = c.tag_name().name();
        match name {
            "title" if it.title.is_empty() => it.title = text_of(c),
            "explicit" => it.explicit = says_explicit(&text_of(c)),
            "link" => {
                if let Some(href) = c.attribute("href") {
                    if it.url.is_empty() && matches!(c.attribute("rel"), None | Some("alternate")) {
                        it.url = href.to_string();
                    }
                } else if it.url.is_empty() {
                    it.url = text_of(c);
                }
            }
            "guid" | "id" => {
                it.guid = text_of(c);
                if it.url.is_empty() && c.attribute("isPermaLink") != Some("false") && it.guid.starts_with("http") {
                    it.url = it.guid.clone();
                }
            }
            "description" => it.summary = text_of(c),
            "summary" if it.summary.is_empty() => it.summary = text_of(c),
            "encoded" => it.content = text_of(c),
            "author" | "creator" if it.author.is_empty() => {
                let a = child(c, "name").map(text_of).unwrap_or_else(|| text_of(c));
                // RSS authors are "mail@example.com (Name)".
                it.author = match (a.find('('), a.rfind(')')) {
                    (Some(l), Some(r)) if r > l => a[l + 1..r].to_string(),
                    _ => a,
                };
            }
            "pubDate" | "date" | "published" if date_text.is_empty() => date_text = text_of(c),
            "updated" | "modified" if date_text.is_empty() => date_text = text_of(c),
            "enclosure" => {
                let url = c.attribute("url").unwrap_or("").to_string();
                let mime = c.attribute("type").unwrap_or("").to_string();
                let length = c.attribute("length").and_then(|l| l.trim().parse().ok()).unwrap_or(0);
                let better = it.enclosure.as_ref().is_none_or(|e: &Enclosure| !is_media(&e.mime, &e.url));
                if !url.is_empty() && better {
                    it.enclosure = Some(Enclosure { url, mime, length });
                }
            }
            "duration" => it.duration = parse_duration(&text_of(c)),
            "image" => {
                if let Some(h) = c.attribute("href") {
                    it.image = h.to_string();
                }
            }
            "thumbnail" => {
                if media_thumb.is_empty() {
                    media_thumb = c.attribute("url").unwrap_or("").to_string();
                }
            }
            "content" | "group" => {
                // media:content / media:group
                let nodes: Vec<_> = if name == "group" { c.children().filter(|x| is(x, "content")).collect() } else { vec![c] };
                for m in nodes {
                    let url = m.attribute("url").unwrap_or("");
                    let mime = m.attribute("type").unwrap_or("");
                    let medium = m.attribute("medium").unwrap_or("");
                    if url.is_empty() {
                        continue;
                    }
                    if medium == "image" || mime.starts_with("image/") {
                        if media_thumb.is_empty() {
                            media_thumb = url.to_string();
                        }
                    } else if (is_media(mime, url) || medium == "audio" || medium == "video") && it.enclosure.is_none() {
                        it.enclosure = Some(Enclosure {
                            url: url.to_string(),
                            mime: mime.to_string(),
                            length: m.attribute("fileSize").and_then(|l| l.parse().ok()).unwrap_or(0),
                        });
                    }
                    if let Some(t) = child(m, "thumbnail").and_then(|t| t.attribute("url")) {
                        if media_thumb.is_empty() {
                            media_thumb = t.to_string();
                        }
                    }
                    if it.duration == 0 {
                        it.duration = m.attribute("duration").and_then(|d| d.parse().ok()).unwrap_or(0);
                    }
                }
                if name == "group" {
                    if let Some(t) = child(c, "thumbnail").and_then(|t| t.attribute("url")) {
                        if media_thumb.is_empty() {
                            media_thumb = t.to_string();
                        }
                    }
                }
            }
            _ => {}
        }
    }
    if it.image.is_empty() {
        it.image = media_thumb;
    }
    // A non-media enclosure (an image) is a picture, not an episode.
    if let Some(e) = &it.enclosure {
        if e.mime.starts_with("image/") {
            if it.image.is_empty() {
                it.image = e.url.clone();
            }
            it.enclosure = None;
        }
    }
    it.published = parse_date(&date_text);
    it
}

fn atom_text(n: roxmltree::Node) -> String {
    match n.attribute("type").unwrap_or("text") {
        "xhtml" => {
            // Inner markup of the wrapping <div>, re-serialized.
            let mut out = String::new();
            let start = n.children().find(|c| c.is_element()).unwrap_or(n);
            for c in start.children() {
                write_xml(c, &mut out);
            }
            out
        }
        "html" | "text/html" => text_of(n),
        _ => html::escape(&text_of(n)),
    }
}

fn write_xml(n: roxmltree::Node, out: &mut String) {
    if n.is_text() {
        out.push_str(&html::escape(n.text().unwrap_or("")));
    } else if n.is_element() {
        let name = n.tag_name().name();
        out.push('<');
        out.push_str(name);
        for a in n.attributes() {
            out.push_str(&format!(" {}=\"{}\"", a.name(), html::escape(a.value())));
        }
        out.push('>');
        for c in n.children() {
            write_xml(c, out);
        }
        if !html::is_void(name) {
            out.push_str(&format!("</{name}>"));
        }
    }
}

fn parse_atom(root: roxmltree::Node) -> ParsedFeed {
    let mut feed = ParsedFeed {
        title: child(root, "title").map(|t| html::inline_text(&atom_text(t))).unwrap_or_default(),
        description: child(root, "subtitle").map(text_of).unwrap_or_default(),
        language: root.attribute(("http://www.w3.org/XML/1998/namespace", "lang")).unwrap_or("").to_string(),
        icon: child_text(root, "icon"),
        ..Default::default()
    };
    if feed.icon.is_empty() {
        feed.icon = child_text(root, "logo");
    }
    for l in root.children().filter(|c| is(c, "link")) {
        if matches!(l.attribute("rel"), None | Some("alternate")) && feed.site_url.is_empty() {
            feed.site_url = l.attribute("href").unwrap_or("").to_string();
        }
    }
    for e in root.children().filter(|c| is(c, "entry")) {
        let mut it = ParsedItem { guid: child_text(e, "id"), ..Default::default() };
        let mut date = String::new();
        let mut updated = String::new();
        for c in e.children().filter(|c| c.is_element()) {
            match c.tag_name().name() {
                "title" if ns_is(&c, "Atom") || c.tag_name().namespace().is_none() => it.title = html::inline_text(&atom_text(c)),
                "link" => {
                    let href = c.attribute("href").unwrap_or("").to_string();
                    match c.attribute("rel").unwrap_or("alternate") {
                        "alternate" if it.url.is_empty() => it.url = href,
                        "enclosure" if it.enclosure.is_none() => {
                            it.enclosure = Some(Enclosure {
                                url: href,
                                mime: c.attribute("type").unwrap_or("").to_string(),
                                length: c.attribute("length").and_then(|l| l.parse().ok()).unwrap_or(0),
                            })
                        }
                        _ => {}
                    }
                }
                "published" | "issued" => date = text_of(c),
                "updated" | "modified" => updated = text_of(c),
                "author" if it.author.is_empty() => it.author = child_text(c, "name"),
                "summary" => it.summary = atom_text(c),
                "content" if ns_is(&c, "Atom") || c.tag_name().namespace().is_none() => {
                    if let Some(src) = c.attribute("src") {
                        if it.url.is_empty() {
                            it.url = src.to_string();
                        }
                    } else {
                        it.content = atom_text(c);
                    }
                }
                "group" => {
                    // YouTube-style media:group: description and thumbnail.
                    if it.summary.is_empty() {
                        it.summary = html::escape(&child_text(c, "description")).replace('\n', "<br>");
                    }
                    if let Some(t) = child(c, "thumbnail").and_then(|t| t.attribute("url")) {
                        it.image = t.to_string();
                    }
                }
                "thumbnail" if it.image.is_empty() => it.image = c.attribute("url").unwrap_or("").to_string(),
                "duration" => it.duration = parse_duration(&text_of(c)),
                _ => {}
            }
        }
        it.published = parse_date(&date).or_else(|| parse_date(&updated));
        feed.items.push(it);
    }
    feed
}

/* ── JSON Feed ──────────────────────────────────────────────── */

fn s(v: &Json, k: &str) -> String {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string()
}

fn parse_json(text: &str) -> Result<ParsedFeed, String> {
    let v: Json = serde_json::from_str(text).map_err(|e| format!("not a valid JSON feed: {e}"))?;
    if !s(&v, "version").contains("jsonfeed.org") && v.get("items").is_none() {
        return Err("not a JSON Feed".into());
    }
    let mut feed = ParsedFeed {
        title: s(&v, "title"),
        site_url: s(&v, "home_page_url"),
        description: s(&v, "description"),
        icon: { let i = s(&v, "icon"); if i.is_empty() { s(&v, "favicon") } else { i } },
        language: s(&v, "language"),
        explicit: false,
        items: vec![],
    };
    for i in v.get("items").and_then(|x| x.as_array()).cloned().unwrap_or_default() {
        let mut it = ParsedItem {
            guid: match i.get("id") {
                Some(Json::String(x)) => x.clone(),
                Some(Json::Number(n)) => n.to_string(),
                _ => String::new(),
            },
            url: { let u = s(&i, "url"); if u.is_empty() { s(&i, "external_url") } else { u } },
            title: s(&i, "title"),
            summary: s(&i, "summary"),
            content: s(&i, "content_html"),
            image: { let im = s(&i, "image"); if im.is_empty() { s(&i, "banner_image") } else { im } },
            ..Default::default()
        };
        if it.content.is_empty() {
            let t = s(&i, "content_text");
            if !t.is_empty() {
                it.content = html::escape(&t).replace('\n', "<br>");
            }
        }
        let authors = i.get("authors").and_then(|a| a.as_array()).and_then(|a| a.first().cloned()).or_else(|| i.get("author").cloned());
        if let Some(a) = authors {
            it.author = s(&a, "name");
        }
        it.published = parse_date(&s(&i, "date_published")).or_else(|| parse_date(&s(&i, "date_modified")));
        if let Some(att) = i.get("attachments").and_then(|a| a.as_array()) {
            for a in att {
                let url = s(a, "url");
                let mime = s(a, "mime_type");
                if !url.is_empty() && is_media(&mime, &url) {
                    it.enclosure = Some(Enclosure { url, mime, length: a.get("size_in_bytes").and_then(|x| x.as_i64()).unwrap_or(0) });
                    it.duration = a.get("duration_in_seconds").and_then(|x| x.as_f64()).unwrap_or(0.0) as i64;
                    break;
                }
            }
        }
        feed.items.push(it);
    }
    Ok(feed)
}

/* ── Dates and durations ────────────────────────────────────── */

/// Dates as feeds write them: RFC 822/2822, RFC 3339 and the usual variants.
pub fn parse_date(raw: &str) -> Option<DateTime<Utc>> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    if let Ok(d) = DateTime::parse_from_rfc3339(t) {
        return Some(d.with_timezone(&Utc));
    }
    if let Ok(d) = DateTime::parse_from_rfc2822(t) {
        return Some(d.with_timezone(&Utc));
    }
    // RFC 822 with zone names chrono does not know, or a full weekday.
    let mut fixed = t.replace(" UTC", " +0000").replace(" Z", " +0000");
    for (name, off) in [
        ("CEST", "+0200"), ("CET", "+0100"), ("GMT", "+0000"), (" UT", " +0000"), ("BST", "+0100"), ("EEST", "+0300"), ("EET", "+0200"), ("IST", "+0530"),
        ("JST", "+0900"), ("AEST", "+1000"), ("AEDT", "+1100"), ("MSK", "+0300"), ("PDT", "-0700"), ("PST", "-0800"),
        ("EDT", "-0400"), ("EST", "-0500"), ("CDT", "-0500"), ("CST", "-0600"), ("MDT", "-0600"), ("MST", "-0700"),
    ] {
        if fixed.ends_with(name) {
            fixed = format!("{}{}", &fixed[..fixed.len() - name.len()], off);
        }
    }
    if let Some((day, rest)) = fixed.split_once(", ") {
        if day.len() > 3 && day.chars().all(char::is_alphabetic) {
            fixed = format!("{}, {}", &day[..3], rest);
        }
    }
    if let Ok(d) = DateTime::parse_from_rfc2822(&fixed) {
        return Some(d.with_timezone(&Utc));
    }
    for f in ["%a, %d %b %Y %H:%M:%S %z", "%d %b %Y %H:%M:%S %z", "%Y-%m-%d %H:%M:%S %z", "%Y-%m-%dT%H:%M:%S%z", "%Y-%m-%dT%H:%M:%S%.f%z"] {
        if let Ok(d) = DateTime::parse_from_str(&fixed, f) {
            return Some(d.with_timezone(&Utc));
        }
    }
    // A weekday that does not match the date (common) fails strict parsing.
    if let Some((day, rest)) = fixed.split_once(", ") {
        if day.chars().all(char::is_alphabetic) {
            if let Ok(d) = DateTime::parse_from_str(rest.trim(), "%d %b %Y %H:%M:%S %z") {
                return Some(d.with_timezone(&Utc));
            }
            if let Ok(d) = DateTime::parse_from_str(rest.trim(), "%d %b %Y %H:%M %z") {
                return Some(d.with_timezone(&Utc));
            }
        }
    }
    for f in ["%Y-%m-%dT%H:%M:%S", "%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%dT%H:%M", "%a, %d %b %Y %H:%M:%S", "%d %b %Y %H:%M:%S"] {
        if let Ok(d) = NaiveDateTime::parse_from_str(&fixed, f) {
            return Some(Utc.from_utc_datetime(&d));
        }
    }
    for f in ["%Y-%m-%d", "%d %b %Y", "%a, %d %b %Y"] {
        if let Ok(d) = NaiveDate::parse_from_str(&fixed, f) {
            return d.and_hms_opt(0, 0, 0).map(|n| Utc.from_utc_datetime(&n));
        }
    }
    None
}

/// `HH:MM:SS`, `MM:SS` or plain seconds.
pub fn parse_duration(raw: &str) -> i64 {
    let t = raw.trim();
    if t.is_empty() {
        return 0;
    }
    if !t.contains(':') {
        return t.parse::<f64>().map(|f| f as i64).unwrap_or(0);
    }
    t.split(':').try_fold(0i64, |acc, p| p.trim().parse::<f64>().ok().map(|n| acc * 60 + n as i64)).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_child_gets_no_explicit_episodes() {
        let rss = |channel: &str| {
            format!(r#"<rss xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd"><channel><title>Show</title>{channel}
              <item><title>Clean</title><guid>1</guid></item>
              <item><title>Rude</title><guid>2</guid><itunes:explicit>explicit</itunes:explicit></item>
            </channel></rss>"#)
        };
        let mut feed = parse(&rss(""), "https://s.example/feed").unwrap();
        assert_eq!(feed.items.len(), 2);
        drop_explicit(&mut feed, true);
        assert_eq!(feed.items.iter().map(|i| i.title.as_str()).collect::<Vec<_>>(), ["Clean"]);
        let mut feed = parse(&rss("<itunes:explicit>yes</itunes:explicit>"), "https://s.example/feed").unwrap();
        drop_explicit(&mut feed, true);
        assert!(feed.items.is_empty());
    }

    const RSS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:content="http://purl.org/rss/1.0/modules/content/" xmlns:dc="http://purl.org/dc/elements/1.1/"
     xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd" xmlns:media="http://search.yahoo.com/mrss/">
<channel>
  <title>Example &amp; News</title>
  <link>https://example.com/</link>
  <description>All the news&nbsp;fit to print</description>
  <language>it</language>
  <itunes:image href="https://example.com/cover.jpg"/>
  <item>
    <title>First &amp;amp; best</title>
    <link>/posts/1</link>
    <guid isPermaLink="false">post-1</guid>
    <pubDate>Tue, 03 Dec 2026 10:00:00 GMT</pubDate>
    <dc:creator>Ada</dc:creator>
    <description><![CDATA[<p>Short <b>summary</b></p>]]></description>
    <content:encoded><![CDATA[<p>Full text <img src="/i.png"></p>]]></content:encoded>
  </item>
  <item>
    <title>Episode 2</title>
    <link>https://example.com/ep2</link>
    <pubDate>Wednesday, 04 Dec 2026 08:00:00 CET</pubDate>
    <enclosure url="https://cdn.example.com/ep2.mp3" length="1234" type="audio/mpeg"/>
    <itunes:duration>1:02:03</itunes:duration>
    <media:thumbnail url="https://example.com/ep2.jpg"/>
  </item>
</channel>
</rss>"#;

    #[test]
    fn rss_with_extensions() {
        let f = parse(RSS, "https://example.com/feed.xml").unwrap();
        assert_eq!(f.title, "Example & News");
        assert_eq!(f.description, "All the news fit to print");
        assert_eq!(f.icon, "https://example.com/cover.jpg");
        assert_eq!(f.language, "it");
        assert_eq!(f.items.len(), 2);
        let a = &f.items[0];
        assert_eq!(a.title, "First & best");
        assert_eq!(a.url, "https://example.com/posts/1");
        assert_eq!(a.guid, "post-1");
        assert_eq!(a.author, "Ada");
        assert!(a.content.contains("Full text"));
        assert_eq!(a.image, "https://example.com/i.png");
        assert_eq!(a.published.unwrap().to_rfc3339(), "2026-12-03T10:00:00+00:00");
        let b = &f.items[1];
        assert_eq!(b.enclosure.as_ref().unwrap().url, "https://cdn.example.com/ep2.mp3");
        assert_eq!(b.duration, 3723);
        assert_eq!(b.image, "https://example.com/ep2.jpg");
        assert_eq!(b.published.unwrap().to_rfc3339(), "2026-12-04T07:00:00+00:00");
        assert_eq!(b.guid, "https://example.com/ep2");
    }

    #[test]
    fn atom_feed() {
        let xml = r#"<?xml version="1.0"?>
<feed xmlns="http://www.w3.org/2005/Atom" xml:lang="en">
  <title type="html">Atom &lt;b&gt;Blog&lt;/b&gt;</title>
  <link rel="self" href="https://blog.ex/atom.xml"/>
  <link href="https://blog.ex/"/>
  <entry>
    <id>tag:blog.ex,2026:1</id>
    <title>Hello</title>
    <link rel="alternate" href="https://blog.ex/hello"/>
    <link rel="enclosure" href="https://blog.ex/a.ogg" type="audio/ogg" length="9"/>
    <updated>2026-12-01T09:30:00+01:00</updated>
    <author><name>Bob</name></author>
    <content type="xhtml"><div xmlns="http://www.w3.org/1999/xhtml"><p>Hi <em>there</em></p></div></content>
  </entry>
</feed>"#;
        let f = parse(xml, "https://blog.ex/atom.xml").unwrap();
        assert_eq!(f.title, "Atom Blog");
        assert_eq!(f.site_url, "https://blog.ex/");
        assert_eq!(f.language, "en");
        let e = &f.items[0];
        assert_eq!(e.guid, "tag:blog.ex,2026:1");
        assert_eq!(e.url, "https://blog.ex/hello");
        assert_eq!(e.author, "Bob");
        assert_eq!(e.content, "<p>Hi <em>there</em></p>");
        assert_eq!(e.published.unwrap().to_rfc3339(), "2026-12-01T08:30:00+00:00");
        assert!(f.is_podcast());
    }

    #[test]
    fn rdf_feed() {
        let xml = r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns="http://purl.org/rss/1.0/" xmlns:dc="http://purl.org/dc/elements/1.1/">
<channel><title>RDF</title><link>https://r.ex/</link></channel>
<item><title>One</title><link>https://r.ex/1</link><dc:date>2026-11-30</dc:date></item>
</rdf:RDF>"#;
        let f = parse(xml, "https://r.ex/rss").unwrap();
        assert_eq!(f.title, "RDF");
        assert_eq!(f.items[0].url, "https://r.ex/1");
        assert!(f.items[0].published.is_some());
    }

    #[test]
    fn json_feed() {
        let j = r#"{"version":"https://jsonfeed.org/version/1.1","title":"J","home_page_url":"https://j.ex/",
          "items":[{"id":1,"url":"https://j.ex/1","content_text":"a\nb","date_published":"2026-12-02T10:00:00Z",
          "authors":[{"name":"Cy"}],"attachments":[{"url":"https://j.ex/1.m4a","mime_type":"audio/x-m4a","duration_in_seconds":61}]}]}"#;
        let f = parse(j, "https://j.ex/feed.json").unwrap();
        assert_eq!(f.title, "J");
        let i = &f.items[0];
        assert_eq!(i.guid, "1");
        assert_eq!(i.content, "a<br>b");
        assert_eq!(i.author, "Cy");
        assert_eq!(i.duration, 61);
        assert_eq!(i.title, "a");
    }

    #[test]
    fn legacy_encoding_is_decoded() {
        let bytes = b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><rss><channel><title>Caf\xe9</title></channel></rss>";
        let text = decode(bytes, None);
        assert_eq!(parse(&text, "https://x.ex/").unwrap().title, "Café");
    }

    #[test]
    fn dates_and_durations() {
        assert!(parse_date("Mon, 2 Dec 2026 10:00:00 EST").is_some());
        assert!(parse_date("2026-12-02 10:00:00").is_some());
        assert!(parse_date("garbage").is_none());
        assert_eq!(parse_duration("90"), 90);
        assert_eq!(parse_duration("01:30"), 90);
    }

    #[test]
    fn detection() {
        assert!(looks_like_feed(RSS));
        assert!(!looks_like_feed("<!doctype html><html><head></head></html>"));
    }
}
