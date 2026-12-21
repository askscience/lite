//! Writing a small EPUB 3 package: what the Reader saves for an arXiv paper
//! (its HTML version, made readable offline) and for a reflowed PDF (the
//! cached conversion). Both then go through the normal EPUB path
//! (`book::open_epub`): sanitizer, table of contents, positions, highlights,
//! read aloud.
//!
//! The package is plain EPUB 3 (mimetype stored first, `container.xml`, an OPF
//! with a manifest and spine, a `nav.xhtml`), so other readers open it too.
//! Chapter bodies are given as XHTML fragments; they are sanitized again when
//! read, like any EPUB.

use std::io::Write;
use std::path::Path;

use crate::html::{escape_attr, escape_text};

/// Package metadata.
#[derive(Debug, Clone, Default)]
pub struct PackageMeta {
    pub title: String,
    pub authors: Vec<String>,
    pub language: String,
    /// `dc:identifier` (e.g. `arXiv:2612.06311v1`).
    pub identifier: String,
    /// `YYYY-MM-DD`.
    pub date: String,
    pub description: String,
    pub subjects: Vec<String>,
    /// `dc:source` (the page it came from).
    pub source: String,
    pub rights: String,
}

/// One chapter: a file in the spine.
#[derive(Debug, Clone, Default)]
pub struct PackageChapter {
    pub title: String,
    /// XHTML body content.
    pub body: String,
}

/// A table of contents entry: the chapter index, an anchor in it, a level
/// (0 = chapter).
#[derive(Debug, Clone)]
pub struct PackageToc {
    pub title: String,
    pub chapter: usize,
    pub anchor: Option<String>,
    pub level: u32,
}

/// A picture in the package (`images/<name>`).
#[derive(Debug, Clone)]
pub struct PackageImage {
    pub name: String,
    pub mime: String,
    pub bytes: Vec<u8>,
}

/// The file name of chapter `i` inside `OEBPS/`.
pub fn chapter_file(i: usize) -> String {
    format!("c{:03}.xhtml", i + 1)
}

/// A minimal stylesheet (the publisher-CSS sanitizer keeps only layout bits).
const STYLE: &str = "figure{margin:1em 0;text-align:center}\nimg{max-width:100%}\nfigcaption{font-size:0.9em}\n\
table{border-collapse:collapse;margin:1em auto}\ntd,th{padding:0.1em 0.5em}\n\
.ltx_equation,.ltx_equationgroup{margin:0.8em 0;text-align:center}\n.ltx_tag_equation{float:right}\n\
.ltx_bibitem{margin-bottom:0.4em}\n.ltx_note_outer{display:none}\n";

fn xml_text(s: &str) -> String {
    // XML 1.0 forbids most C0 controls.
    escape_text(&s.chars().filter(|c| matches!(c, '\t' | '\n' | '\r') || !c.is_control()).collect::<String>())
}

fn opf(meta: &PackageMeta, chapters: &[PackageChapter], images: &[PackageImage], math: &[bool]) -> String {
    let mut m = String::new();
    m.push_str(&format!("    <dc:identifier id=\"uid\">{}</dc:identifier>\n", xml_text(if meta.identifier.is_empty() { "urn:liteaura:reader" } else { &meta.identifier })));
    m.push_str(&format!("    <dc:title>{}</dc:title>\n", xml_text(&meta.title)));
    m.push_str(&format!("    <dc:language>{}</dc:language>\n", xml_text(if meta.language.is_empty() { "en" } else { &meta.language })));
    for a in &meta.authors {
        m.push_str(&format!("    <dc:creator>{}</dc:creator>\n", xml_text(a)));
    }
    if !meta.date.is_empty() {
        m.push_str(&format!("    <dc:date>{}</dc:date>\n", xml_text(&meta.date)));
    }
    if !meta.description.is_empty() {
        m.push_str(&format!("    <dc:description>{}</dc:description>\n", xml_text(&meta.description)));
    }
    for s in &meta.subjects {
        m.push_str(&format!("    <dc:subject>{}</dc:subject>\n", xml_text(s)));
    }
    if !meta.source.is_empty() {
        m.push_str(&format!("    <dc:source>{}</dc:source>\n", xml_text(&meta.source)));
    }
    if !meta.rights.is_empty() {
        m.push_str(&format!("    <dc:rights>{}</dc:rights>\n", xml_text(&meta.rights)));
    }
    m.push_str("    <meta property=\"dcterms:modified\">2026-01-01T00:00:00Z</meta>\n");
    let mut manifest = String::from(
        "    <item id=\"nav\" href=\"nav.xhtml\" media-type=\"application/xhtml+xml\" properties=\"nav\"/>\n    <item id=\"css\" href=\"style.css\" media-type=\"text/css\"/>\n",
    );
    let mut spine = String::new();
    for i in 0..chapters.len() {
        let props = if math.get(i).copied().unwrap_or(false) { " properties=\"mathml\"" } else { "" };
        manifest.push_str(&format!("    <item id=\"c{i}\" href=\"{}\" media-type=\"application/xhtml+xml\"{props}/>\n", chapter_file(i)));
        spine.push_str(&format!("    <itemref idref=\"c{i}\"/>\n"));
    }
    for (k, im) in images.iter().enumerate() {
        manifest.push_str(&format!("    <item id=\"img{k}\" href=\"images/{}\" media-type=\"{}\"/>\n", escape_attr(&im.name), escape_attr(&im.mime)));
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\" unique-identifier=\"uid\">\n  <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n{m}  </metadata>\n  <manifest>\n{manifest}  </manifest>\n  <spine>\n{spine}  </spine>\n</package>\n"
    )
}

fn nav(title: &str, toc: &[PackageToc]) -> String {
    let mut out = String::new();
    let mut depth = 0u32;
    let mut open_li = Vec::<bool>::new();
    out.push_str("<ol>");
    open_li.push(false);
    for e in toc {
        let level = e.level.min(depth + 1);
        while depth < level {
            out.push_str("<ol>");
            open_li.push(false);
            depth += 1;
        }
        while depth > level {
            if open_li.pop().unwrap_or(false) {
                out.push_str("</li>");
            }
            out.push_str("</ol>");
            depth -= 1;
        }
        if let Some(last) = open_li.last_mut() {
            if *last {
                out.push_str("</li>");
            }
            *last = true;
        }
        let href = match &e.anchor {
            Some(a) => format!("{}#{}", chapter_file(e.chapter), a),
            None => chapter_file(e.chapter),
        };
        out.push_str(&format!("<li><a href=\"{}\">{}</a>", escape_attr(&href), xml_text(&e.title)));
    }
    while let Some(o) = open_li.pop() {
        if o {
            out.push_str("</li>");
        }
        out.push_str("</ol>");
    }
    // A nested <ol> must sit inside an <li>: the walker above opens lists
    // right after an <a>, which is where they belong.
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE html>\n<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\">\n<head><title>{}</title></head>\n<body><nav epub:type=\"toc\" id=\"toc\">{}</nav></body>\n</html>\n",
        xml_text(title),
        out
    )
}

fn chapter_doc(title: &str, body: &str, lang: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE html>\n<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\" xmlns:m=\"http://www.w3.org/1998/Math/MathML\" lang=\"{}\" xml:lang=\"{}\">\n<head><title>{}</title><link rel=\"stylesheet\" type=\"text/css\" href=\"style.css\"/></head>\n<body>\n{}\n</body>\n</html>\n",
        escape_attr(lang),
        escape_attr(lang),
        xml_text(title),
        body
    )
}

/// Write the package to `dest` (through a temporary file renamed at the end,
/// so a half-written package is never read).
pub fn write(dest: &Path, meta: &PackageMeta, chapters: &[PackageChapter], toc: &[PackageToc], images: &[PackageImage]) -> Result<(), String> {
    if chapters.is_empty() {
        return Err("nothing to save".into());
    }
    let dir = dest.parent().ok_or("no folder")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let tmp = dir.join(format!(".reader-package-{}.part", uuid::Uuid::new_v4()));
    let result = (|| -> Result<(), String> {
        let file = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        let mut z = zip::ZipWriter::new(file);
        let stored = zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);
        let deflated = zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        let e = |e: zip::result::ZipError| e.to_string();
        let w = |e: std::io::Error| e.to_string();
        z.start_file("mimetype", stored).map_err(e)?;
        z.write_all(b"application/epub+zip").map_err(w)?;
        z.start_file("META-INF/container.xml", deflated).map_err(e)?;
        z.write_all(
            b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<container version=\"1.0\" xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\">\n  <rootfiles><rootfile full-path=\"OEBPS/content.opf\" media-type=\"application/oebps-package+xml\"/></rootfiles>\n</container>\n",
        )
        .map_err(w)?;
        let math: Vec<bool> = chapters.iter().map(|c| c.body.contains("<math")).collect();
        z.start_file("OEBPS/content.opf", deflated).map_err(e)?;
        z.write_all(opf(meta, chapters, images, &math).as_bytes()).map_err(w)?;
        z.start_file("OEBPS/nav.xhtml", deflated).map_err(e)?;
        let toc_or_chapters: Vec<PackageToc> = if toc.is_empty() {
            chapters.iter().enumerate().map(|(i, c)| PackageToc { title: c.title.clone(), chapter: i, anchor: None, level: 0 }).collect()
        } else {
            toc.to_vec()
        };
        z.write_all(nav(&meta.title, &toc_or_chapters).as_bytes()).map_err(w)?;
        z.start_file("OEBPS/style.css", deflated).map_err(e)?;
        z.write_all(STYLE.as_bytes()).map_err(w)?;
        let lang = if meta.language.is_empty() { "en" } else { meta.language.as_str() };
        for (i, c) in chapters.iter().enumerate() {
            z.start_file(format!("OEBPS/{}", chapter_file(i)), deflated).map_err(e)?;
            z.write_all(chapter_doc(&c.title, &c.body, lang).as_bytes()).map_err(w)?;
        }
        for im in images {
            z.start_file(format!("OEBPS/images/{}", im.name), stored).map_err(e)?;
            z.write_all(&im.bytes).map_err(w)?;
        }
        z.finish().map_err(e)?;
        Ok(())
    })();
    match result {
        Ok(()) => std::fs::rename(&tmp, dest).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("cannot save {}: {e}", dest.display())
        }),
        Err(err) => {
            let _ = std::fs::remove_file(&tmp);
            Err(err)
        }
    }
}

/// Decode standard base64 (data URIs of pictures); whitespace is skipped.
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    fn val(c: u8) -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        } as u32)
    }
    let clean: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace() && *b != b'=').collect();
    let mut out = Vec::with_capacity(clean.len() * 3 / 4);
    for chunk in clean.chunks(4) {
        let mut n = 0u32;
        for (i, c) in chunk.iter().enumerate() {
            n |= val(*c)? << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
        if chunk.len() == 1 {
            return None;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round() {
        assert_eq!(base64_decode("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(base64_decode("aGVs bG8gd29ybGQ=").unwrap(), b"hello world");
        assert!(base64_decode("a").is_none());
        assert!(base64_decode("@@@@").is_none());
    }

    #[test]
    fn package_opens_as_a_book() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("p.epub");
        let meta = PackageMeta { title: "A Paper".into(), authors: vec!["Ann".into(), "Bob".into()], identifier: "arXiv:1234.5678v2".into(), ..Default::default() };
        let chapters = vec![
            PackageChapter { title: "Abstract".into(), body: "<h1>A Paper</h1><p>We show <math alttext=\"x\"><mi>x</mi></math>.</p>".into() },
            PackageChapter { title: "1 Intro".into(), body: "<section id=\"S1\"><h2>1 Intro</h2><p>See <img src=\"images/f1.png\" alt=\"fig\"/></p><h3 id=\"S1.SS1\">1.1 More</h3></section>".into() },
        ];
        let toc = vec![
            PackageToc { title: "Abstract".into(), chapter: 0, anchor: None, level: 0 },
            PackageToc { title: "1 Intro".into(), chapter: 1, anchor: None, level: 0 },
            PackageToc { title: "1.1 More".into(), chapter: 1, anchor: Some("S1.SS1".into()), level: 1 },
        ];
        let png = vec![0x89, b'P', b'N', b'G', 0, 0];
        write(&dest, &meta, &chapters, &toc, &[PackageImage { name: "f1.png".into(), mime: "image/png".into(), bytes: png.clone() }]).unwrap();
        let b = crate::book::open(&dest).unwrap();
        assert_eq!(b.meta.title, "A Paper");
        assert_eq!(b.meta.authors, vec!["Ann", "Bob"]);
        assert_eq!(b.meta.identifier, "arXiv:1234.5678v2");
        assert_eq!(b.chapters.len(), 2);
        assert_eq!(b.toc.len(), 3);
        assert_eq!(b.toc[2].anchor.as_deref(), Some("S1.SS1"));
        assert_eq!(b.toc[2].level, 1);
        let h = b.chapter_html(1, "B").unwrap();
        assert!(h.contains("/api/reader/books/B/res?p=OEBPS/images/f1.png"), "{h}");
        assert!(b.chapter_html(0, "B").unwrap().contains("<math alttext=\"x\"><mi>x</mi></math>"));
        assert_eq!(b.resource("OEBPS/images/f1.png").unwrap().1, png);
    }
}
