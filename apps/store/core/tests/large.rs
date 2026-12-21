//! A catalogue the size of Debian main (~4,000 desktop and console apps,
//! names and descriptions in several languages), as DEP-11 YAML and as
//! AppStream XML: how long the index takes to build and to load.
//!
//! `cargo test --release -p lite-store-core --test large -- --nocapture`
//! prints the numbers for docs/store.md. With `LITE_STORE_LARGE_KEEP=DIR` the
//! catalogues stay in DIR/<dep11|xml>/ as a root for `LITE_STORE_ROOT` (the
//! store window against a full-size catalogue).

use std::io::Write;
use std::path::Path;
use std::time::Instant;

use lite_store_core::appstream::Lang;
use lite_store_core::index::Index;
use lite_store_core::sources;

const N: usize = 4000;
const LANGS: [&str; 6] = ["de", "es", "fr", "it", "pt_BR", "ru"];
const CATS: [&str; 8] = ["Graphics", "AudioVideo", "Development", "Office", "Game", "Network", "System", "Utility"];

fn gz(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let f = std::fs::File::create(path).unwrap();
    let mut e = flate2::write::GzEncoder::new(f, flate2::Compression::default());
    e.write_all(text.as_bytes()).unwrap();
    e.finish().unwrap();
}

fn dep11() -> String {
    let mut s = String::from("---\nFile: DEP-11\nVersion: '1.0'\nSuite: trixie\nComponent: main\nOrigin: debian-trixie-main\nMediaBaseUrl: https://appstream.debian.org/media/pool\n");
    for i in 0..N {
        let kind = if i % 5 == 0 { "console-application" } else { "desktop-application" };
        s.push_str(&format!("---\nType: {kind}\nID: org.example.App{i}.desktop\nPackage: app{i}\nName:\n  C: App {i}\n"));
        for l in LANGS {
            s.push_str(&format!("  {l}: App {i} ({l})\n"));
        }
        s.push_str(&format!("Summary:\n  C: Tool number {i} for everyday work\n"));
        for l in LANGS {
            s.push_str(&format!("  {l}: Werkzeug {i} {l}\n"));
        }
        s.push_str("Description:\n  C: >-\n    <p>This is a long description of the application, written to look like the\n    ones in Debian: two paragraphs and a list.</p>\n    <ul>\n      <li>Feature one</li>\n      <li>Feature two</li>\n      <li>Feature three</li>\n    </ul>\n    <p>Second paragraph with more words to parse and keep.</p>\n");
        for l in &LANGS[2..5] {
            s.push_str(&format!("  {l}: >-\n    <p>Beschreibung {l} der Anwendung.</p>\n"));
        }
        s.push_str(&format!("Categories:\n- {}\n- {}\nKeywords:\n  C:\n  - word{i}\n  - tool\n", CATS[i % 8], CATS[(i + 3) % 8]));
        s.push_str(&format!("Icon:\n  cached:\n  - name: app{i}_org.example.App{i}.png\n    width: 64\n    height: 64\n  remote:\n  - url: org/example/App{i}/icon.png\n    width: 128\n    height: 128\n"));
        s.push_str(&format!("Screenshots:\n- default: true\n  caption:\n    C: Main window\n  thumbnails:\n  - url: org/example/App{i}/a/image-1_624x351.png\n    width: 624\n    height: 351\n  source-image:\n    url: org/example/App{i}/a/image-1_orig.png\n    width: 1920\n    height: 1080\n"));
        s.push_str(&format!("Releases:\n- version: 1.{i}.0\n  unix-timestamp: {}\n- version: 1.{}.0\n  unix-timestamp: {}\n", 1_700_000_000 + i, i.saturating_sub(1), 1_690_000_000 + i));
        s.push_str(&format!("Launchable:\n  desktop-id:\n  - org.example.App{i}.desktop\nProjectLicense: GPL-3.0+\nUrl:\n  homepage: https://example.org/app{i}\n"));
    }
    s
}

fn xml() -> String {
    let mut s = String::from("<?xml version=\"1.0\"?>\n<components version=\"0.16\" origin=\"fedora\" media_baseurl=\"https://dl.fedoraproject.org/media\">\n");
    for i in 0..N {
        s.push_str(&format!("<component type=\"desktop-application\"><id>org.example.X{i}</id><pkgname>x{i}</pkgname><name>X {i}</name>"));
        for l in LANGS {
            s.push_str(&format!("<name xml:lang=\"{l}\">X {i} {l}</name><summary xml:lang=\"{l}\">Werkzeug {i}</summary>"));
        }
        s.push_str(&format!("<summary>Tool {i}</summary><description><p>Long description of the application.</p><ul><li>One</li><li>Two</li></ul><p>More.</p></description>"));
        for l in &LANGS[2..5] {
            s.push_str(&format!("<description xml:lang=\"{l}\"><p>Beschreibung {l}.</p></description>"));
        }
        s.push_str(&format!("<categories><category>{}</category></categories><keywords><keyword>k{i}</keyword></keywords>", CATS[i % 8]));
        s.push_str(&format!("<icon type=\"cached\" width=\"64\" height=\"64\">x{i}.png</icon><icon type=\"remote\" width=\"128\">https://example.org/x{i}.png</icon>"));
        s.push_str(&format!("<screenshots><screenshot type=\"default\"><caption>Main</caption><image type=\"source\" width=\"1920\" height=\"1080\">a/x{i}.png</image><image type=\"thumbnail\" width=\"624\" height=\"351\">a/x{i}_t.png</image></screenshot></screenshots>"));
        s.push_str(&format!("<releases><release version=\"2.{i}\" timestamp=\"{}\"/></releases><launchable type=\"desktop-id\">org.example.X{i}.desktop</launchable></component>\n", 1_700_000_000 + i));
    }
    s.push_str("</components>\n");
    s
}

fn run(name: &str, path: &str, text: String) {
    let root = std::env::temp_dir().join(format!("lite-store-large-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let size = text.len();
    let t = Instant::now();
    gz(&root.join(path), &text);
    let write = t.elapsed();
    drop(text);
    let srcs = sources::discover(&root);
    assert_eq!(srcs.len(), 1, "{srcs:?}");
    let cache = root.join("cache");
    let lang = Lang::new("it_IT.UTF-8");
    let (ix, built) = Index::open(&srcs, &root, &cache, &lang);
    assert!(built.rebuilt);
    assert_eq!(ix.entries.len(), N);
    let (ix2, loaded) = Index::open(&srcs, &root, &cache, &lang);
    assert!(!loaded.rebuilt);
    assert_eq!(ix2.entries.len(), N);
    let t = Instant::now();
    let hits = ix2.search("werkzeug", 50);
    let search = t.elapsed();
    assert_eq!(hits.len(), 50);
    let first = ix2.by_pkg(if name == "dep11" { "app7" } else { "x7" }).unwrap();
    assert!(ix2.entries[first].name.contains("it"), "the Italian name: {}", ix2.entries[first].name);
    let d = ix2.detail(first).unwrap();
    assert!(d.description.contains("Beschreibung it"), "{}", d.description);
    assert!(d.shots[0].thumb.starts_with("https://"), "{:?}", d.shots[0]);
    let index_bytes: u64 = std::fs::read_dir(&cache).unwrap().flatten().map(|e| e.metadata().unwrap().len()).sum();
    println!(
        "{name}: {N} components, {:.1} MB of text ({:.0} ms to write), index built in {} ms, loaded in {} ms, search {} us, index files {:.1} MB",
        size as f64 / 1e6,
        write.as_secs_f64() * 1e3,
        built.millis,
        loaded.millis,
        search.as_micros(),
        index_bytes as f64 / 1e6
    );
    if let Some(keep) = std::env::var_os("LITE_STORE_LARGE_KEEP") {
        let to = Path::new(&keep).join(name);
        let _ = std::fs::remove_dir_all(&to);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        let _ = std::fs::remove_dir_all(&cache);
        std::fs::rename(&root, &to).unwrap();
        return;
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn large_dep11() {
    run("dep11", "var/lib/swcatalog/yaml/debian-trixie-main_Components-amd64.yml.gz", dep11());
}

#[test]
fn large_xml() {
    run("xml", "usr/share/swcatalog/xml/fedora.xml.gz", xml());
}
