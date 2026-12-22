//! `lite-impress --mcp` through its real stdio server, in a private home.
//! Set up by scripts/port-plugin.py: add a test per tool as it is ported.

use lite_mcp::testing::{Sandbox, TIMEOUT};

const BIN: &str = env!("CARGO_BIN_EXE_lite-impress");

#[test]
fn lists_liteauras_tools() {
    let sb = Sandbox::new("impress");
    let mut c = sb.start(BIN);
    assert_eq!(c.server_info()["name"], "lite-impress");
    let tools = c.list_tools(TIMEOUT).unwrap();
    let mut names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["slide_create", "slide_delete", "slide_edit", "slide_element", "slide_export", "slide_image", "slide_import", "slide_list", "slide_read", "slide_shape", "slide_table", "slide_write"]);
}

#[test]
fn a_deck_from_start_to_export() {
    use serde_json::json;
    let sb = Sandbox::new("impress-edit");
    let mut c = sb.start(BIN);
    let v = sb.ok(&mut c, "slide_create", json!({ "title": "Trip", "theme": "ocean", "slides": [
        { "layout": "title", "title": "Trip", "transition": "fade" },
        { "title": "Days", "bullets": ["Sea", "Hills"], "reveal": "bullets", "notes": "Slowly" }
    ] }));
    let id = v["deck_id"].as_str().unwrap().to_string();
    assert!(id.ends_with("Documents/Trip.odp"));
    let png = {
        let mut out = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(80, 40, image::Rgba([10, 120, 200, 255])).write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    };
    std::fs::write(sb.home().join("sea.png"), png).unwrap();
    let p = sb.ok(&mut c, "slide_image", json!({ "index": 1, "path": "sea.png", "placement": "right" }));
    let t = sb.ok(&mut c, "slide_table", json!({ "title": "Costs", "rows": [["Item", "Cost"], ["Train", "40"]] }));
    assert_eq!(t["index"], 2);
    let s = sb.ok(&mut c, "slide_shape", json!({ "index": 2, "shape": "ellipse", "text": "Cheap" }));
    let r = sb.ok(&mut c, "slide_read", json!({}));
    let e = &r["slides"][2]["elements"];
    assert_eq!((&r["theme"], &r["slides"][1]["image_side"], &e[0]["id"], &e[1]["id"]), (&json!("ocean"), &json!("right"), &t["element_id"], &s["element_id"]));
    let media = r["slides"][1]["elements"][0]["src"].clone();
    // The ids hold from one call to the next.
    sb.ok(&mut c, "slide_element", json!({ "element_id": s["element_id"], "action": "back" }));
    sb.ok(&mut c, "slide_element", json!({ "element_id": t["element_id"], "rows": [["Item", "Cost"], ["Bus", "9"]] }));
    sb.ok(&mut c, "slide_image", json!({ "index": 1, "element_id": p["element_id"], "placement": "left" }));
    sb.ok(&mut c, "slide_image", json!({ "index": 0, "media": media, "placement": "full" }));
    sb.ok(&mut c, "slide_edit", json!({ "index": 1, "slide": { "title": "Two days", "bullets": ["Sea"] } }));
    let r = sb.ok(&mut c, "slide_read", json!({ "deck_id": "Trip" }));
    let l = &r["slides"];
    assert_eq!((&l[2]["elements"][0]["id"], &l[2]["elements"][1]["rows"][1][0]), (&s["element_id"], &json!("Bus")));
    assert_eq!((&l[1]["title"], &l[1]["image_side"], l[1]["elements"].as_array().map(Vec::len)), (&json!("Two days"), &json!("left"), Some(1)));
    assert_eq!(l[0]["elements"][0]["behind"], true);
    sb.err(&mut c, "slide_write", json!({ "slides": [] }));
    sb.err(&mut c, "slide_image", json!({ "path": "/etc/hostname" }));
    for f in ["pdf", "pptx"] {
        // An unoptimized build draws the pages of a PDF slowly.
        let r = c.call("slide_export", json!({ "format": f }), TIMEOUT * 10).unwrap();
        let e: serde_json::Value = serde_json::from_str(&r.text()).unwrap();
        assert!(std::fs::metadata(e["path"].as_str().unwrap()).unwrap().len() > 1000);
    }
    let i = sb.ok(&mut c, "slide_import", json!({ "path": "Documents/Trip.pptx" }));
    assert_eq!(i["count"], 3);
    sb.err(&mut c, "slide_delete", json!({ "deck_id": id }));
    sb.ok(&mut c, "slide_delete", json!({ "deck_id": id, "confirm": true }));
    assert!(!std::path::Path::new(&id).exists());
}
