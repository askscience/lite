//! `lite-reader --mcp` through its real stdio server, in a private home: the
//! library, opening (and the message the window gets), reading, search,
//! highlights, bookmarks, settings, finishing and removing books, on small
//! EPUBs written here. Discover is only checked for its argument errors: no
//! test touches the network.

use std::io::Write;
use std::path::{Path, PathBuf};

use lite_mcp::testing::{Sandbox, TIMEOUT};
use serde_json::json;

const BIN: &str = env!("CARGO_BIN_EXE_lite-reader");

/// An EPUB 3 with one chapter per `(title, paragraphs)`.
fn epub(path: &Path, title: &str, author: &str, chapters: &[(&str, &[&str])]) {
    let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    let stored = zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let o = zip::write::FileOptions::default();
    z.start_file("mimetype", stored).unwrap();
    z.write_all(b"application/epub+zip").unwrap();
    z.start_file("META-INF/container.xml", o).unwrap();
    z.write_all(br#"<?xml version="1.0"?><container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#).unwrap();
    let mut manifest = String::from(r#"<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>"#);
    let mut spine = String::new();
    let mut nav = String::new();
    for (i, (t, _)) in chapters.iter().enumerate() {
        manifest += &format!(r#"<item id="c{i}" href="c{i}.xhtml" media-type="application/xhtml+xml"/>"#);
        spine += &format!(r#"<itemref idref="c{i}"/>"#);
        nav += &format!(r#"<li><a href="c{i}.xhtml">{t}</a></li>"#);
    }
    z.start_file("OEBPS/content.opf", o).unwrap();
    write!(
        z,
        r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>{title}</dc:title><dc:creator>{author}</dc:creator><dc:language>en</dc:language><dc:identifier id="id">urn:test:{title}</dc:identifier></metadata><manifest>{manifest}</manifest><spine>{spine}</spine></package>"#
    )
    .unwrap();
    z.start_file("OEBPS/nav.xhtml", o).unwrap();
    write!(z, r#"<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><body><nav epub:type="toc"><ol>{nav}</ol></nav></body></html>"#).unwrap();
    for (i, (t, paras)) in chapters.iter().enumerate() {
        z.start_file(format!("OEBPS/c{i}.xhtml"), o).unwrap();
        let body: String = paras.iter().map(|p| format!("<p>{p}</p>")).collect();
        write!(z, r#"<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml"><body><h1>{t}</h1>{body}</body></html>"#).unwrap();
    }
    z.finish().unwrap();
}

fn library(home: &Path) -> (PathBuf, PathBuf) {
    let books = home.join("Books");
    std::fs::create_dir_all(&books).unwrap();
    let dune = books.join("dune.epub");
    epub(
        &dune,
        "Dune",
        "Frank Herbert",
        &[
            ("Arrakis", &["The desert planet is dry.", "Paul looks at the dunes."]),
            ("The Spice", &["The spice must flow across the sand.", "Worms guard the spice."]),
            ("Fremen", &["The Fremen live in the deep desert."]),
        ],
    );
    let other = books.join("emma.epub");
    epub(&other, "Emma", "Jane Austen", &[("Volume I", &["Emma Woodhouse, handsome, clever, and rich."])]);
    (dune, other)
}

#[test]
fn tools_are_listed_with_schemas_and_hints() {
    let sb = Sandbox::new("reader-list");
    let mut c = sb.start(BIN);
    assert_eq!(c.server_info()["name"], "lite-reader");
    assert!(c.instructions().split_whitespace().count() < 120);
    let tools = c.list_tools(TIMEOUT).unwrap();
    let mut names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        ["reader_arxiv", "reader_bookmarks", "reader_catalogs", "reader_discover", "reader_download", "reader_finished", "reader_highlights", "reader_library", "reader_open", "reader_read", "reader_read_aloud", "reader_remove", "reader_search", "reader_settings"]
    );
    let get = |n: &str| tools.iter().find(|t| t.name == n).unwrap();
    for n in ["reader_library", "reader_read", "reader_search", "reader_discover"] {
        assert!(get(n).read_only(), "{n}");
    }
    assert!(get("reader_remove").destructive());
    assert_eq!(get("reader_search").input_schema["required"], json!(["query"]));
    let full: usize = tools.iter().map(|t| t.raw.to_string().len()).sum();
    eprintln!("reader: instructions {} chars, tools/list {} chars", c.instructions().len(), full);
}

#[test]
fn reader_tools_end_to_end() {
    let sb = Sandbox::new("reader-tools");
    let home = sb.home();
    let (dune, _) = library(&home);
    let window = sb.listen("lite-reader");
    let widgets = sb.listen("lite-reader-widgets");
    let mut c = sb.start(BIN);

    // Nothing open yet.
    assert!(sb.err(&mut c, "reader_read", json!({})).contains("no book is open"));
    let lib = sb.ok(&mut c, "reader_library", json!({}));
    assert_eq!(lib["count"], 2);
    assert!(lib["current"].is_null());
    assert_eq!(sb.ok(&mut c, "reader_library", json!({ "query": "herbert" }))["books"][0]["title"], "Dune");

    // Open at a chapter: the position is saved, the window is told.
    let o = sb.ok(&mut c, "reader_open", json!({ "book": "Dune", "chapter": 2 }));
    assert_eq!(o["chapter_number"], 2);
    assert_eq!(o["chapter_title"], "The Spice");
    let id = o["book_id"].as_str().unwrap().to_string();
    assert_eq!(window.messages(), [format!("open {id} 1:0")]);
    assert!(widgets.messages().contains(&"refresh".to_string()));
    assert_eq!(sb.ok(&mut c, "reader_library", json!({}))["current"]["title"], "Dune");

    // Read the chapter the user is on.
    let r = sb.ok(&mut c, "reader_read", json!({}));
    assert_eq!(r["chapter"], 2);
    assert!(r["text"].as_str().unwrap().contains("The spice must flow"), "{r}");
    assert_eq!(r["truncated"], false);
    let r = sb.ok(&mut c, "reader_read", json!({ "chapter": 1, "to_chapter": 3 }));
    assert!(r["text"].as_str().unwrap().contains("## Fremen"));
    let r = sb.ok(&mut c, "reader_read", json!({ "chapter": "fremen", "max_chars": 500 }));
    assert_eq!(r["chapter_title"], "Fremen");

    // Search, and open at a phrase.
    let s = sb.ok(&mut c, "reader_search", json!({ "query": "SPICE" }));
    assert_eq!(s["count"], 3);
    assert_eq!(s["hits"][0]["chapter"], 1);
    let o = sb.ok(&mut c, "reader_open", json!({ "query": "deep desert" }));
    assert_eq!(o["chapter"], 2);
    assert!(o["offset"].as_u64().unwrap() > 0);
    let o = sb.ok(&mut c, "reader_open", json!({ "location": "1:5" }));
    assert_eq!((o["chapter"].clone(), o["offset"].clone()), (json!(1), json!(5)));

    // Highlights: add by quote, change the note, export to Documents, delete.
    let h = sb.ok(&mut c, "reader_highlights", json!({ "action": "add", "quote": "Worms guard the spice", "note": "danger", "color": "green" }));
    let hid = h["highlight"]["highlight_id"].as_str().unwrap().to_string();
    assert_eq!(h["highlight"]["color"], "green");
    assert_eq!(h["highlight"]["chapter"], 1);
    assert!(sb.err(&mut c, "reader_highlights", json!({ "action": "add", "quote": "not in this book at all" })).contains("not in"));
    let h = sb.ok(&mut c, "reader_highlights", json!({ "action": "note", "highlight_id": hid, "note": "beware" }));
    assert_eq!(h["highlight"]["note"], "beware");
    assert_eq!(sb.ok(&mut c, "reader_highlights", json!({}))["count"], 1);
    assert_eq!(sb.ok(&mut c, "reader_highlights", json!({ "all_books": true }))["highlights"][0]["book_title"], "Dune");
    let e = sb.ok(&mut c, "reader_highlights", json!({ "action": "export", "save": true }));
    assert!(e["markdown"].as_str().unwrap().contains("> Worms guard the spice"));
    let saved = home.join(e["path"].as_str().unwrap());
    assert!(saved.starts_with(home.join("Documents")) && saved.is_file(), "{saved:?}");
    sb.ok(&mut c, "reader_highlights", json!({ "action": "delete", "highlight_id": hid }));
    assert_eq!(sb.ok(&mut c, "reader_highlights", json!({}))["count"], 0);

    // Bookmarks where the user is.
    let b = sb.ok(&mut c, "reader_bookmarks", json!({ "action": "add" }));
    assert_eq!(b["bookmark"]["label"], "The Spice");
    let bid = b["bookmark"]["bookmark_id"].as_str().unwrap().to_string();
    assert_eq!(sb.ok(&mut c, "reader_bookmarks", json!({}))["count"], 1);
    sb.ok(&mut c, "reader_bookmarks", json!({ "action": "delete", "bookmark_id": bid }));
    assert!(sb.err(&mut c, "reader_bookmarks", json!({ "action": "delete", "bookmark_id": "nope" })).contains("not found"));

    // Settings: read, change, clamp.
    assert_eq!(sb.ok(&mut c, "reader_settings", json!({}))["settings"]["theme"], "auto");
    let s = sb.ok(&mut c, "reader_settings", json!({ "theme": "sepia", "size": "120%", "line_height": 9 }));
    assert_eq!(s["settings"]["theme"], "sepia");
    assert_eq!(s["settings"]["size"], 120);
    assert_eq!(s["settings"]["line_height"], 2.4);
    assert!(window.messages().contains(&"refresh".to_string()));

    // Finished, then not.
    assert_eq!(sb.ok(&mut c, "reader_finished", json!({ "book": "Emma" }))["finished"], true);
    assert_eq!(sb.ok(&mut c, "reader_library", json!({ "filter": "finished" }))["count"], 1);
    sb.ok(&mut c, "reader_finished", json!({ "book": "Emma", "finished": false }));

    // Read aloud is not in Lite; catalogues and Discover argument errors.
    assert!(sb.err(&mut c, "reader_read_aloud", json!({ "action": "start" })).contains("not available"));
    assert_eq!(sb.ok(&mut c, "reader_catalogs", json!({}))["catalogs"], json!([]));
    assert!(sb.err(&mut c, "reader_catalogs", json!({ "action": "remove", "catalog": "nope" })).contains("nope"));
    assert!(sb.err(&mut c, "reader_discover", json!({ "source": "catalog" })).contains("which catalogue"));
    assert!(sb.err(&mut c, "reader_download", json!({})).contains("required"));
    let a = sb.ok(&mut c, "reader_arxiv", json!({ "action": "follow", "category": "cs.LG" }));
    assert_eq!(a["follows"], json!(["cs.LG"]));
    assert!(!sb.ok(&mut c, "reader_arxiv", json!({}))["categories"].as_array().unwrap().is_empty());

    // Remove: the file stays unless deleting it is confirmed.
    assert!(sb.err(&mut c, "reader_remove", json!({})).contains("book required"));
    assert!(sb.err(&mut c, "reader_remove", json!({ "book": "Dune", "delete_file": true })).contains("confirm"));
    assert!(dune.is_file());
    let r = sb.ok(&mut c, "reader_remove", json!({ "book": "Dune", "delete_file": true, "confirm": true }));
    assert_eq!(r["file_deleted"], true);
    assert!(!dune.exists());
    assert_eq!(sb.ok(&mut c, "reader_library", json!({ "rescan": true }))["count"], 1);
}

#[test]
fn a_file_opens_by_path_and_comics_have_no_text() {
    let sb = Sandbox::new("reader-path");
    let home = sb.home();
    let dl = home.join("Downloads");
    std::fs::create_dir_all(&dl).unwrap();
    epub(&dl.join("story.epub"), "A Story", "Someone", &[("One", &["Once upon a time."])]);
    let cbz = home.join("Books");
    std::fs::create_dir_all(&cbz).unwrap();
    let mut z = zip::ZipWriter::new(std::fs::File::create(cbz.join("comic.cbz")).unwrap());
    z.start_file("p1.png", zip::write::FileOptions::default()).unwrap();
    z.write_all(b"x").unwrap();
    z.finish().unwrap();
    let _window = sb.listen("lite-reader");
    let mut c = sb.start(BIN);
    let o = sb.ok(&mut c, "reader_open", json!({ "path": "Downloads/story.epub" }));
    assert_eq!(o["title"], "A Story");
    assert!(o["here"].as_str().unwrap().contains("Once upon"));
    assert!(sb.err(&mut c, "reader_read", json!({ "book": "comic" })).contains("comic"));
}
