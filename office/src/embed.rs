//! Files of other programs inside of a document. A .pptx keeps them as packages or as the
//! storages of older programs, an OpenDocument file as folders of its own or as storages;
//! what one holds is put into the form the other reads, and nothing in it changes.

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};

use crate::keep;

/// A kind of package: the end of its name, its type, the program that opens it and that
/// program's number, and what tells it apart.
pub struct Kind {
    pub ext: &'static str,
    pub mime: &'static str,
    pub program: &'static str,
    class: &'static str,
    mark: &'static str,
}

const fn kind(ext: &'static str, mime: &'static str, program: &'static str, class: &'static str, mark: &'static str) -> Kind {
    Kind { ext, mime, program, class, mark }
}

const KINDS: [Kind; 13] = [
    kind("docx", "application/vnd.openxmlformats-officedocument.wordprocessingml.document", "Word.Document.12", "F4754C9B-64F5-4B40-8AF4-679732AC0607", "wordprocessingml.document.main+xml"),
    kind("docm", "application/vnd.ms-word.document.macroEnabled.12", "Word.DocumentMacroEnabled.12", "18A06B6B-2F3F-4E2B-A611-52BE631B2D22", "ms-word.document.macroEnabled.main+xml"),
    kind("xlsx", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", "Excel.Sheet.12", "00020830-0000-0000-C000-000000000046", "spreadsheetml.sheet.main+xml"),
    kind("xlsm", "application/vnd.ms-excel.sheet.macroEnabled.12", "Excel.SheetMacroEnabled.12", "00020832-0000-0000-C000-000000000046", "ms-excel.sheet.macroEnabled.main+xml"),
    kind("xlsb", "application/vnd.ms-excel.sheet.binary.macroEnabled.12", "Excel.SheetBinaryMacroEnabled.12", "00020833-0000-0000-C000-000000000046", "ms-excel.sheet.binary.macroEnabled.main"),
    kind("pptx", "application/vnd.openxmlformats-officedocument.presentationml.presentation", "PowerPoint.Show.12", "CF4F55F4-8F87-4D47-80BB-5808164BB3F8", "presentationml.presentation.main+xml"),
    kind("pptm", "application/vnd.ms-powerpoint.presentation.macroEnabled.12", "PowerPoint.ShowMacroEnabled.12", "DC020317-E6E2-4A62-B9FA-B3EFE16626F4", "ms-powerpoint.presentation.macroEnabled.main+xml"),
    kind("odt", "application/vnd.oasis.opendocument.text", "Word.OpenDocumentText.12", "", ""),
    kind("ods", "application/vnd.oasis.opendocument.spreadsheet", "Excel.OpenDocumentSpreadsheet.12", "", ""),
    kind("odp", "application/vnd.oasis.opendocument.presentation", "PowerPoint.OpenDocumentPresentation.12", "", ""),
    kind("odg", "application/vnd.oasis.opendocument.graphics", "", "", ""),
    kind("odc", "application/vnd.oasis.opendocument.chart", "", "", ""),
    kind("odf", "application/vnd.oasis.opendocument.formula", "", "", ""),
];

/// What a package is, by what it says itself.
pub fn kind_of(package: &[u8]) -> Option<&'static Kind> {
    if let Some(m) = keep::part(package, "mimetype") {
        let m = String::from_utf8_lossy(&m).trim().to_string();
        return KINDS.iter().find(|k| k.mime == m || m.strip_suffix("-template").is_some_and(|m| m == k.mime));
    }
    let types = keep::part(package, "[Content_Types].xml")?;
    let types = String::from_utf8_lossy(&types);
    KINDS.iter().find(|k| !k.mark.is_empty() && types.contains(k.mark))
}

/// Whether this is a storage as programs before the packages wrote them.
pub fn is_storage(data: &[u8]) -> bool {
    data.starts_with(&[0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1])
}

fn stream(data: &[u8], name: &str) -> Option<Vec<u8>> {
    let mut c = cfb::CompoundFile::open(Cursor::new(data)).ok()?;
    let mut out = Vec::new();
    c.open_stream(name).ok()?.read_to_end(&mut out).ok()?;
    Some(out)
}

/// The package a storage was put around.
pub fn unstored(data: &[u8]) -> Option<Vec<u8>> {
    is_storage(data).then(|| stream(data, "/Package")).flatten().filter(|d| keep::is_package(d))
}

/// The program a storage belongs to, as it calls itself (`Equation.3`).
pub fn program(data: &[u8]) -> Option<String> {
    let s = stream(data, "/\u{1}CompObj")?;
    let word = |at: usize| Some(u32::from_le_bytes(s.get(at..at + 4)?.try_into().ok()?));
    // The name for people, a format of the clipboard, then the name for programs.
    let at = 28 + 4 + word(28)? as usize;
    let at = at + 4 + match word(at)? { 0 => 0, 0xffff_ffff | 0xffff_fffe => 4, n => n as usize };
    let n = word(at)? as usize;
    let name = String::from_utf8_lossy(s.get(at + 4..at.checked_add(4)?.checked_add(n)?)?).trim_end_matches('\0').to_string();
    (!name.is_empty() && name.len() < 40 && name.chars().all(|c| c.is_ascii_alphanumeric() || ".-_".contains(c))).then_some(name)
}

/// The number of a program as storages have it.
fn class(text: &str) -> Option<[u8; 16]> {
    let hex: String = text.chars().filter(|c| *c != '-').collect();
    let mut b = [0u8; 16];
    for (i, v) in b.iter_mut().enumerate() {
        *v = u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    b[..4].reverse();
    b[4..6].reverse();
    b[6..8].reverse();
    Some(b)
}

/// A storage around a package of one of the newer programs.
pub fn stored(package: &[u8]) -> Option<Vec<u8>> {
    let kind = kind_of(package)?;
    let class = class(kind.class)?;
    let mut about = vec![1, 0, 0xfe, 0xff, 3, 0x0a, 0, 0, 0xff, 0xff, 0xff, 0xff];
    about.extend_from_slice(&class);
    let mut text = |s: &str| {
        about.extend_from_slice(&(s.len() as u32 + 1).to_le_bytes());
        about.extend_from_slice(s.as_bytes());
        about.push(0);
    };
    text(kind.program);
    // No format of the clipboard: a name of nothing.
    about.extend_from_slice(&[0; 4]);
    about.extend_from_slice(&(kind.program.len() as u32 + 1).to_le_bytes());
    about.extend_from_slice(kind.program.as_bytes());
    about.push(0);
    about.extend_from_slice(&0x71b2_39f4u32.to_le_bytes());
    about.extend_from_slice(&[0; 12]);
    let mut c = cfb::CompoundFile::create_with_version(cfb::Version::V3, Cursor::new(Vec::new())).ok()?;
    c.create_stream("/\u{1}CompObj").ok()?.write_all(&about).ok()?;
    c.create_stream("/Package").ok()?.write_all(package).ok()?;
    c.flush().ok()?;
    let mut out = c.into_inner().into_inner();
    // The first entry of the list of streams is the storage itself, with its number.
    let first = u32::from_le_bytes(out.get(48..52)?.try_into().ok()?) as usize;
    let at = (first + 1) * 512 + 80;
    out.get_mut(at..at + 16)?.copy_from_slice(&class);
    Some(out)
}

/// A folder of an OpenDocument package as a package of its own.
pub fn folder(parts: &BTreeMap<String, Vec<u8>>, name: &str) -> Option<Vec<u8>> {
    let within = format!("{name}/");
    let main = parts.get(&format!("{within}content.xml"))?;
    let head = String::from_utf8_lossy(main);
    let list = parts.get("META-INF/manifest.xml").map(|m| String::from_utf8_lossy(m).into_owned()).unwrap_or_default();
    let typed = |path: &str| {
        let at = list.find(&format!("full-path=\"{}\"", keep::esc(path)))?;
        let (from, to) = (list[..at].rfind('<')?, at + list[at..].find('>')?);
        list[from..to].split("media-type=\"").nth(1)?.split('"').next().map(String::from)
    };
    let known = || {
        let k = [("<office:text", "text"), ("<office:spreadsheet", "spreadsheet"), ("<office:presentation", "presentation"), ("<office:drawing", "graphics"), ("<office:chart", "chart")].iter().find(|k| head.contains(k.0)).map_or("formula", |k| k.1);
        format!("application/vnd.oasis.opendocument.{k}")
    };
    let mime = typed(&within).filter(|m| m.starts_with("application/vnd.oasis.opendocument.")).unwrap_or_else(known);
    let mut entries = vec![("/".to_string(), mime.clone())];
    let mut out: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for (k, d) in parts.iter().filter_map(|(k, d)| Some((k.strip_prefix(&within)?, d))).filter(|p| !p.0.is_empty() && !p.0.ends_with('/')) {
        entries.push((k.to_string(), typed(&format!("{within}{k}")).unwrap_or_else(|| if k.ends_with(".xml") { "text/xml".into() } else { String::new() })));
        out.insert(k.to_string(), d.clone());
    }
    out.insert("mimetype".into(), mime.into_bytes());
    let empty = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<manifest:manifest xmlns:manifest=\"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0\" manifest:version=\"1.3\"></manifest:manifest>";
    out.insert("META-INF/manifest.xml".into(), keep::manifest_add(empty.as_bytes(), &entries)?);
    keep::write_package(&out)
}

/// The files of an OpenDocument package for a folder `name` of another one, with their
/// types; the first is the folder itself.
#[allow(clippy::type_complexity)]
pub fn unfolded(package: &[u8], name: &str) -> Option<(Vec<(String, String)>, Vec<(String, Vec<u8>)>)> {
    let parts = keep::parts(package)?;
    let mime = String::from_utf8_lossy(parts.get("mimetype")?).trim().to_string();
    if !mime.starts_with("application/vnd.oasis.opendocument.") || !parts.contains_key("content.xml") {
        return None;
    }
    let mut types = vec![(format!("{name}/"), mime)];
    let mut files = Vec::new();
    for (k, d) in parts.into_iter().filter(|p| p.0 != "mimetype" && !p.0.starts_with("META-INF/") && !p.0.ends_with('/')) {
        types.push((format!("{name}/{k}"), if k.ends_with(".xml") { "text/xml".into() } else { String::new() }));
        files.push((format!("{name}/{k}"), d));
    }
    Some((types, files))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(files: &[(&str, &str)]) -> Vec<u8> {
        keep::write_package(&files.iter().map(|(n, d)| (n.to_string(), d.as_bytes().to_vec())).collect()).unwrap()
    }

    #[test]
    fn a_storage_holds_a_package_and_says_whose_it_is() {
        let p = package(&[("[Content_Types].xml", "<Types><Override ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/></Types>"), ("xl/workbook.xml", "<workbook/>")]);
        assert_eq!(kind_of(&p).map(|k| k.ext), Some("xlsx"));
        let s = stored(&p).unwrap();
        assert!(is_storage(&s) && unstored(&s).as_deref() == Some(&p[..]));
        assert_eq!(program(&s).as_deref(), Some("Excel.Sheet.12"));
        let c = cfb::CompoundFile::open(Cursor::new(&s[..])).unwrap();
        assert_eq!(c.root_entry().clsid().to_string().to_uppercase(), "00020830-0000-0000-C000-000000000046");
        assert!(stored(b"no package").is_none() && program(b"no storage").is_none());
    }

    #[test]
    fn a_folder_is_a_package_and_back() {
        let parts: BTreeMap<String, Vec<u8>> = [
            ("Object 1/content.xml", "<office:document-content><office:body><office:spreadsheet/></office:body></office:document-content>"),
            ("Object 1/Pictures/a.png", "dots"),
            ("Object 10/content.xml", "<math/>"),
            ("content.xml", "<x/>"),
            ("META-INF/manifest.xml", "<manifest:manifest><manifest:file-entry manifest:media-type=\"image/png\" manifest:full-path=\"Object 1/Pictures/a.png\"/></manifest:manifest>"),
        ]
        .into_iter()
        .map(|(n, d)| (n.to_string(), d.as_bytes().to_vec()))
        .collect();
        let p = folder(&parts, "Object 1").unwrap();
        assert_eq!(kind_of(&p).map(|k| k.ext), Some("ods"));
        assert_eq!(folder(&parts, "Object 10").as_deref().and_then(kind_of).map(|k| k.ext), Some("odf"));
        let list = String::from_utf8(keep::part(&p, "META-INF/manifest.xml").unwrap()).unwrap();
        assert!(list.contains("full-path=\"Pictures/a.png\" manifest:media-type=\"image/png\""), "{list}");
        let (types, files) = unfolded(&p, "Object 3").unwrap();
        assert_eq!(types[0], ("Object 3/".to_string(), "application/vnd.oasis.opendocument.spreadsheet".to_string()));
        assert_eq!(files.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["Object 3/Pictures/a.png", "Object 3/content.xml"]);
        assert_eq!(files[1].1, parts["Object 1/content.xml"]);
        assert!(folder(&parts, "Object 2").is_none());
    }
}
