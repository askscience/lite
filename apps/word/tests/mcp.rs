//! `lite-word --mcp` through its real stdio server, in a private home.
//! Set up by scripts/port-plugin.py: add a test per tool as it is ported.

use lite_mcp::testing::{Sandbox, TIMEOUT};

const BIN: &str = env!("CARGO_BIN_EXE_lite-word");

#[test]
fn lists_liteauras_tools() {
    let sb = Sandbox::new("word");
    let mut c = sb.start(BIN);
    assert_eq!(c.server_info()["name"], "lite-word");
    let tools = c.list_tools(TIMEOUT).unwrap();
    let mut names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["doc_append", "doc_comment", "doc_comments", "doc_create", "doc_delete", "doc_design", "doc_edit", "doc_export", "doc_find", "doc_footnote", "doc_import", "doc_insert_image", "doc_list", "doc_read", "doc_replace", "doc_templates", "doc_write"]);
}

#[test]
fn writes_edits_and_exports() {
    let sb = Sandbox::new("word-edit");
    let mut c = sb.start(BIN);
    use serde_json::json;
    let v = sb.ok(&mut c, "doc_create", json!({ "content": "# Trip\n\nWe leave *Monday* at nine.[^1]\n\n[^1]: Local time.\n\n- socks\n- maps", "template": "report" }));
    let id = v["doc_id"].as_str().unwrap().to_string();
    assert!(id.ends_with("Documents/Trip.odt"), "{id}");
    assert!(std::path::Path::new(&id).is_file());
    sb.ok(&mut c, "doc_edit", json!({ "old": "nine", "new": "ten" }));
    sb.ok(&mut c, "doc_append", json!({ "content": "## Costs\n\n| What | Price |\n|---|---|\n| Bus | 12 |" }));
    let md = sb.ok(&mut c, "doc_read", json!({}))["content"].as_str().unwrap().to_string();
    for s in ["*Monday* at ten.[^1]", "[^1]: Local time.", "- socks", "## Costs", "| Bus", "Trip"] {
        assert!(md.contains(s), "{s} in {md}");
    }
    let cm = sb.ok(&mut c, "doc_comment", json!({ "anchor": "maps", "text": "Paper ones?" }));
    sb.ok(&mut c, "doc_comment", json!({ "action": "reply", "comment_id": cm["comment_id"], "text": "Yes" }));
    let l = sb.ok(&mut c, "doc_comments", json!({ "doc_id": "Trip" }));
    assert_eq!((l["count"].as_u64(), l["comments"][0]["anchor"].as_str(), l["comments"][0]["replies"][0]["text"].as_str()), (Some(1), Some("maps"), Some("Yes")));
    sb.ok(&mut c, "doc_footnote", json!({ "after": "socks", "text": "Wool.", "kind": "endnote" }));
    sb.err(&mut c, "doc_replace", json!({ "find": "S", "replace": "z", "match_case": true }));
    assert_eq!(sb.ok(&mut c, "doc_find", json!({ "text": "MONDAY" }))["count"], 1);
    let d = sb.ok(&mut c, "doc_design", json!({ "template": "classic", "cover": true, "margin_left": 30 }));
    assert_eq!((d["design"]["template"].as_str(), d["design"]["header"].as_bool()), (Some("classic"), Some(true)));
    sb.err(&mut c, "doc_design", json!({ "margin_left": 300 }));
    for f in ["pdf", "docx"] {
        let e = sb.ok(&mut c, "doc_export", json!({ "format": f }));
        assert!(std::fs::metadata(e["path"].as_str().unwrap()).unwrap().len() > 1000);
    }
    sb.ok(&mut c, "doc_write", json!({ "doc_id": "Trip", "content": "- one\n- two\n\nDone[^1]\n\n[^1]: Yes." }));
    let md = sb.ok(&mut c, "doc_read", json!({ "doc_id": "Trip" }))["content"].as_str().unwrap().to_string();
    assert!(md.starts_with("- one\n- two") && md.contains("Done[^1]") && !md.contains("Monday"), "{md}");
    // The exported .docx opens as a document of its own, notes and comments in it.
    let docx = id.replace("Trip.odt", "Trip.docx");
    let r = sb.ok(&mut c, "doc_read", json!({ "doc_id": docx }));
    assert!(r["content"].as_str().unwrap().contains("[^e1]"), "{r}");
    sb.err(&mut c, "doc_read", json!({ "doc_id": "/etc/passwd" }));
    sb.ok(&mut c, "doc_delete", json!({ "doc_id": id }));
    assert!(!std::path::Path::new(&id).exists());
}
