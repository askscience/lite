//! "Strict Open XML" files (.docx, .xlsx, .pptx saved as such): the same document with
//! other names for the namespaces and percentages with a sign. They are read, and saved,
//! as the usual kind, which every program opens.

use std::io::{Cursor, Read};

use zip::ZipArchive;

use crate::keep;

const PURL: &str = "http://purl.oclc.org/ooxml/";

/// The package as the usual kind when it is a strict one, otherwise as it is.
pub fn loosened(bytes: Vec<u8>) -> Vec<u8> {
    if !is_strict(&bytes) {
        return bytes;
    }
    let Some(mut parts) = keep::parts(&bytes) else { return bytes };
    for (name, data) in &mut parts {
        if !(name.ends_with(".xml") || name.ends_with(".rels")) || name.starts_with("customXml/") {
            continue;
        }
        if let Ok(s) = std::str::from_utf8(data) {
            *data = part(s).into_bytes();
        }
    }
    keep::write_package(&parts).unwrap_or(bytes)
}

fn is_strict(bytes: &[u8]) -> bool {
    if !keep::is_package(bytes) {
        return false;
    }
    let Ok(mut z) = ZipArchive::new(Cursor::new(bytes)) else { return false };
    let mut s = Vec::new();
    z.by_name("_rels/.rels").is_ok_and(|f| f.take(1 << 20).read_to_end(&mut s).is_ok()) && String::from_utf8_lossy(&s).contains(PURL)
}

fn part(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find(PURL) {
        out.push_str(&rest[..i]);
        let tail = &rest[i + PURL.len()..];
        let n = tail.find(['"', '\'', '<', ' ']).unwrap_or(tail.len());
        out.push_str(&usual(&tail[..n]));
        rest = &tail[n..];
    }
    out.push_str(rest);
    percents(&out.replacen(" conformance=\"strict\"", "", 1))
}

/// The usual name of a namespace or a kind of relationship.
fn usual(tail: &str) -> String {
    const HOST: &str = "http://schemas.openxmlformats.org/";
    if let Some(m) = tail.strip_prefix("officeDocument/relationships/metadata/") {
        return format!("{HOST}package/2006/relationships/metadata/{m}");
    }
    let tail = tail.replace("extendedProperties", "extended-properties").replace("customProperties", "custom-properties");
    match tail.split_once('/') {
        Some((area, name)) => format!("{HOST}{area}/2006/{name}"),
        None => format!("{HOST}{tail}/2006"),
    }
}

/// `val="75%"` of drawings is `val="75000"` there; in a chart it is 75.
fn percents(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut done = 0;
    let b = s.as_bytes();
    for (i, _) in s.match_indices("%\"") {
        let from = b[done..i].iter().rposition(|c| !(c.is_ascii_digit() || matches!(c, b'.' | b'-'))).map_or(done, |p| done + p + 1);
        // The whole value of an attribute of a tag.
        if from == i || from < 2 || &b[from - 2..from] != b"=\"" {
            continue;
        }
        let Some(tag) = s[..from].rfind('<').map(|t| &s[t + 1..from]).filter(|t| !t.contains('>')) else { continue };
        let Ok(v) = s[from..i].parse::<f64>() else { continue };
        let v = match tag.split_once(':').map(|t| t.0) {
            Some("a" | "p" | "dgm" | "p14" | "a14") => v * 1000.0,
            Some("c") => v,
            _ => continue,
        };
        out.push_str(&s[done..from]);
        out.push_str(&(v.round() as i64).to_string());
        done = i + 1;
    }
    out.push_str(&s[done..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_names_become_the_usual_ones() {
        let s = part(r#"<workbook xmlns="http://purl.oclc.org/ooxml/spreadsheetml/main" xmlns:r="http://purl.oclc.org/ooxml/officeDocument/relationships" conformance="strict"><a:gs pos="0%"><a:tint val="37.5%"/></a:gs><c:gapWidth val="150%"/><t x="5%">7%"</t></workbook>"#);
        assert_eq!(s, r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><a:gs pos="0"><a:tint val="37500"/></a:gs><c:gapWidth val="150"/><t x="5%">7%"</t></workbook>"#);
        assert_eq!(usual("officeDocument/relationships/extendedProperties"), "http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties");
        assert_eq!(usual("officeDocument/relationships/metadata/thumbnail"), "http://schemas.openxmlformats.org/package/2006/relationships/metadata/thumbnail");
    }

    #[test]
    fn other_files_stay_as_they_are() {
        assert_eq!(loosened(b"text".to_vec()), b"text");
        let mut parts = std::collections::BTreeMap::new();
        parts.insert("_rels/.rels".to_string(), format!("<Relationships><Relationship Type=\"{PURL}officeDocument/relationships/officeDocument\"/></Relationships>").into_bytes());
        let made = loosened(keep::write_package(&parts).unwrap());
        assert!(String::from_utf8(keep::parts(&made).unwrap()["_rels/.rels"].clone()).unwrap().contains("schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument"));
    }
}
