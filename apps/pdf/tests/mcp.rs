//! `lite-pdf --mcp` through its real stdio server, in a private home: every
//! tool on real files, the disk history behind `pdf_undo`, the Trash, and the
//! messages the window and the widgets get.

use lite_mcp::testing::{Sandbox, TIMEOUT};
use serde_json::json;

const BIN: &str = env!("CARGO_BIN_EXE_lite-pdf");

/// A PDF of `pages` pages, each with a heading and a line of text.
fn sample(pages: usize, word: &str) -> Vec<u8> {
    let md = (0..pages).map(|i| format!("# Page {}\n\n{word} on page {}.\n\n", i + 1, i + 1)).collect::<Vec<_>>().join("\\pagebreak\n\n");
    lite_pdf_core::ops::create(&md, "", "markdown").unwrap()
}

#[test]
fn tools_are_listed_with_schemas_and_hints() {
    let sb = Sandbox::new("pdf-list");
    let mut c = sb.start(BIN);
    assert_eq!(c.server_info()["name"], "lite-pdf");
    assert!(c.instructions().split_whitespace().count() < 120);
    let tools = c.list_tools(TIMEOUT).unwrap();
    let mut names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["pdf_add_note", "pdf_annotate", "pdf_delete", "pdf_delete_pages", "pdf_list", "pdf_merge", "pdf_read", "pdf_reorder", "pdf_replace_text", "pdf_rotate", "pdf_undo", "pdf_watermark"]);
    let get = |n: &str| tools.iter().find(|t| t.name == n).unwrap();
    for n in ["pdf_list", "pdf_read"] {
        assert!(get(n).read_only(), "{n}");
    }
    for n in ["pdf_delete", "pdf_delete_pages"] {
        assert!(get(n).destructive(), "{n}");
    }
    assert_eq!(get("pdf_annotate").input_schema["required"], json!(["kind", "rect"]));
    let full: usize = tools.iter().map(|t| t.raw.to_string().len()).sum();
    eprintln!("pdf: instructions {} chars, tools/list {} chars", c.instructions().len(), full);
}

/// A long PDF comes in a few calls: whole pages up to the limit, then where to
/// continue, with nothing missing and nothing twice.
#[test]
fn a_long_pdf_is_read_in_ranges() {
    let sb = Sandbox::new("pdf-ranges");
    let docs = sb.home().join("Documents");
    std::fs::create_dir_all(&docs).unwrap();
    let long = docs.join("Long.pdf");
    std::fs::write(&long, sample(40, &"Forecast of growth and prices ".repeat(50))).unwrap();
    let mut c = sb.start(BIN);
    let id = long.to_string_lossy().to_string();
    let total = sb.ok(&mut c, "pdf_read", json!({ "pdf_id": id, "page": 0 }))["page_count"].as_u64().unwrap();
    let (mut next, mut seen, mut calls) = (0, Vec::new(), 0);
    loop {
        let r = sb.ok(&mut c, "pdf_read", json!({ "pdf_id": id, "pages": format!("{next}-") }));
        calls += 1;
        let text = r["content"].as_str().unwrap();
        assert!(text.chars().count() < 26_000, "{} characters", text.chars().count());
        seen.extend(text.lines().filter_map(|l| l.strip_prefix("--- Page ")?.strip_suffix(" ---")?.parse::<u64>().ok()));
        let Some(n) = r["next_page"].as_u64() else { break };
        assert_eq!(seen.last(), Some(&n), "the next page follows the last one read");
        assert!(r["truncated"].as_str().unwrap().contains(&format!("continue from page {n}")), "{r}");
        next = n;
        assert!(calls < 20);
    }
    assert!(calls > 1 && calls < 10, "{calls} calls");
    assert_eq!(seen, (1..=total).collect::<Vec<_>>());
    // Without pages: the same first part, not the whole file.
    assert!(sb.ok(&mut c, "pdf_read", json!({ "pdf_id": id }))["next_page"].as_u64().is_some());
}

#[test]
fn pdf_tools_end_to_end() {
    let sb = Sandbox::new("pdf-tools");
    let home = sb.home();
    let docs = home.join("Documents");
    std::fs::create_dir_all(&docs).unwrap();
    let a = docs.join("Report.pdf");
    let b = docs.join("Annex.pdf");
    std::fs::write(&a, sample(3, "Alpha")).unwrap();
    std::fs::write(&b, sample(2, "Beta")).unwrap();
    let a_id = a.to_string_lossy().to_string();
    let window = sb.listen("lite-pdf");
    let widgets = sb.listen("lite-pdf-widgets");
    let mut c = sb.start(BIN);

    // Nothing yet: list is empty, a call without pdf_id says so.
    assert_eq!(sb.ok(&mut c, "pdf_list", json!({}))["count"], 0);
    assert!(sb.err(&mut c, "pdf_read", json!({})).contains("No PDFs"));

    // Read by path: every page joined, or one page.
    let r = sb.ok(&mut c, "pdf_read", json!({ "pdf_id": a_id }));
    assert_eq!(r["page_count"], 3);
    assert_eq!(r["title"], "Report");
    let text = r["content"].as_str().unwrap();
    assert!(text.contains("--- Page 1 ---") && text.contains("--- Page 3 ---") && text.contains("Alpha"), "{text}");
    let r = sb.ok(&mut c, "pdf_read", json!({ "pdf_id": a_id, "page": 1 }));
    assert!(r["content"].as_str().unwrap().contains("page 2"));

    // A range, open at the end, a list; wrong ones say what is right.
    let r = sb.ok(&mut c, "pdf_read", json!({ "pdf_id": a_id, "pages": "1-" }));
    let text = r["content"].as_str().unwrap();
    assert!(!text.contains("--- Page 1 ---") && text.contains("--- Page 2 ---") && text.contains("--- Page 3 ---"), "{text}");
    assert!(r.get("next_page").is_none() && r.get("truncated").is_none(), "{r}");
    let r = sb.ok(&mut c, "pdf_read", json!({ "pdf_id": a_id, "pages": "0,2-90" }));
    assert!(!r["content"].as_str().unwrap().contains("--- Page 2 ---"), "{r}");
    assert!(sb.err(&mut c, "pdf_read", json!({ "pdf_id": a_id, "pages": "3-5" })).contains("pages 0 to 2"));
    assert!(sb.err(&mut c, "pdf_read", json!({ "pdf_id": a_id, "pages": "first" })).contains("0-19"));

    // Rotate: the file changes, the window and the widgets hear of it, the
    // PDF becomes the recent one.
    let r = sb.ok(&mut c, "pdf_rotate", json!({ "pdf_id": a_id, "degrees": 90, "pages": [0] }));
    assert_eq!(r["page_count"], 3);
    assert_eq!(window.messages(), [format!("changed {a_id}")]);
    assert_eq!(widgets.messages(), ["refresh"]);
    let r = sb.ok(&mut c, "pdf_list", json!({}));
    assert_eq!(r["documents"][0]["pdf_id"], a_id);
    assert_eq!(r["documents"][0]["page_count"], 3);

    // Without pdf_id the tools use the PDF opened last; a title works too.
    let r = sb.ok(&mut c, "pdf_add_note", json!({ "text": "Check this" }));
    assert_eq!(r["pdf_id"], a_id);
    let r = sb.ok(&mut c, "pdf_annotate", json!({ "pdf_id": "Report", "kind": "highlight", "rect": [50, 700, 200, 20], "text": "key line", "color": [1, 1, 0] }));
    assert_eq!(r["kind"], "highlight");
    let comments = lite_pdf_core::craft::comments(&std::fs::read(&a).unwrap()).unwrap();
    assert!(comments.iter().any(|c| c.text.as_deref() == Some("Check this") && c.author.as_deref() == Some("Assistant")), "{comments:?}");
    assert!(sb.err(&mut c, "pdf_annotate", json!({ "kind": "box" })).contains("rect"));

    // Watermark, merge, reorder, delete pages.
    sb.ok(&mut c, "pdf_watermark", json!({ "pdf_id": a_id, "text": "DRAFT" }));
    let r = sb.ok(&mut c, "pdf_merge", json!({ "pdf_id": a_id, "other_id": b.to_string_lossy() }));
    assert_eq!(r["page_count"], 5);
    let r = sb.ok(&mut c, "pdf_reorder", json!({ "pdf_id": a_id, "order": [4, 0, 1] }));
    assert_eq!(r["page_count"], 3);
    let first = sb.ok(&mut c, "pdf_read", json!({ "pdf_id": a_id, "page": 0 }));
    assert!(first["content"].as_str().unwrap().contains("Beta"), "{first}");
    let r = sb.ok(&mut c, "pdf_delete_pages", json!({ "pdf_id": a_id, "pages": [0] }));
    assert_eq!(r["page_count"], 2);

    // Undo steps back through the saved versions, redo forward.
    let r = sb.ok(&mut c, "pdf_undo", json!({ "pdf_id": a_id }));
    assert_eq!((r["page_count"].as_u64(), r["redo"].as_bool()), (Some(3), Some(false)));
    assert_eq!(r["label"], "delete pages");
    let r = sb.ok(&mut c, "pdf_undo", json!({ "pdf_id": a_id, "redo": true }));
    assert_eq!(r["page_count"], 2);

    // Find and replace: a miss saves nothing.
    let before = std::fs::read(&b).unwrap();
    let msg = sb.err(&mut c, "pdf_replace_text", json!({ "pdf_id": b.to_string_lossy(), "old": "Nowhere", "new": "x" }));
    assert!(msg.contains("was not found"), "{msg}");
    assert_eq!(std::fs::read(&b).unwrap(), before);
    let r = sb.ok(&mut c, "pdf_replace_text", json!({ "pdf_id": b.to_string_lossy(), "old": "Beta", "new": "Beta" }));
    assert_eq!(r["replaced"], 2);

    // Delete moves the file to the Trash and drops it from the list.
    assert!(sb.err(&mut c, "pdf_delete", json!({})).contains("pdf_id"));
    let r = sb.ok(&mut c, "pdf_delete", json!({ "pdf_id": b.to_string_lossy() }));
    assert!(!b.exists());
    assert!(std::path::Path::new(r["trashed"].as_str().unwrap()).is_file());
    let r = sb.ok(&mut c, "pdf_list", json!({}));
    assert_eq!(r["count"], 1);
}
