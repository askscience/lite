//! `lite-browser --mcp` through its real stdio server, in a private home.
//! Set up by scripts/port-plugin.py: add a test per tool as it is ported.

use lite_mcp::testing::{Sandbox, TIMEOUT};

const BIN: &str = env!("CARGO_BIN_EXE_lite-browser");

#[test]
fn lists_liteauras_tools() {
    let sb = Sandbox::new("browser");
    let mut c = sb.start(BIN);
    assert_eq!(c.server_info()["name"], "lite-browser");
    let tools = c.list_tools(TIMEOUT).unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["browser_find", "browser_open", "browser_print", "browser_read", "browser_search", "browser_zoom"]);
}

#[test]
fn open_and_search_go_to_the_window() {
    let sb = Sandbox::new("browser");
    let app = sb.listen("lite-browser");
    let mut c = sb.start(BIN);
    let r = sb.ok(&mut c, "browser_open", serde_json::json!({ "url": "example.com" }));
    assert_eq!(r["url"], "https://example.com");
    let r = sb.ok(&mut c, "browser_search", serde_json::json!({ "query": "rust webview" }));
    assert!(r["url"].as_str().unwrap().contains("rust"), "{r}");
    let got = app.messages();
    assert_eq!(got[0], "open https://example.com");
    assert!(got[1].starts_with("open https://"), "{got:?}");
}

#[test]
fn window_tools_need_the_window() {
    let sb = Sandbox::new("browser");
    let mut c = sb.start(BIN);
    assert!(sb.err(&mut c, "browser_find", serde_json::json!({ "query": "x" })).contains("not open"));
    assert!(sb.err(&mut c, "browser_print", serde_json::json!({})).contains("not open"));
    let app = sb.listen("lite-browser");
    let r = sb.ok(&mut c, "browser_zoom", serde_json::json!({ "level": 1.5 }));
    assert_eq!(r["level"], "150");
    assert_eq!(app.messages(), ["zoom 150"]);
}

#[test]
fn zoom_for_a_host_is_stored() {
    let sb = Sandbox::new("browser");
    let mut c = sb.start(BIN);
    let r = sb.ok(&mut c, "browser_zoom", serde_json::json!({ "level": "in", "host": "https://www.example.com/page" }));
    assert_eq!(r["host"], "example.com");
    assert_eq!(r["zoom"], 110);
    let r = sb.ok(&mut c, "browser_zoom", serde_json::json!({ "level": 80, "host": "example.com" }));
    assert_eq!(r["zoom"], 80);
}

#[test]
fn read_refuses_without_a_url() {
    let sb = Sandbox::new("browser");
    let mut c = sb.start(BIN);
    assert!(sb.err(&mut c, "browser_read", serde_json::json!({})).contains("url required"));
}
