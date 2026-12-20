//! The client, catalog and pool against a real server process
//! (`lite-mcp test-server`).

use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use lite_mcp::{catalog, AppEntry, Client, McpError, Pool};
use serde_json::json;

const BIN: &str = env!("CARGO_BIN_EXE_lite-mcp");
const T: Duration = Duration::from_secs(10);

fn server(envs: &[(&str, &str)]) -> Client {
    let mut cmd = Command::new(BIN);
    cmd.arg("test-server");
    for (k, v) in envs {
        cmd.env(k, v);
    }
    Client::start(cmd, T).expect("server starts")
}

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("lite-mcp-it-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn initialize_list_and_call() {
    let mut c = server(&[]);
    assert_eq!(c.init["protocolVersion"], lite_mcp::PROTOCOL_VERSION);
    assert_eq!(c.server_info()["name"], "lite-mcp-test");
    assert_eq!(c.instructions(), "A test server.");
    let tools = c.list_tools(T).unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["echo", "sleep", "fail", "exit"]);
    assert!(tools[0].read_only() && !tools[0].destructive());
    assert_eq!(tools[0].title.as_deref(), Some("Echo"));

    let r = c.call("echo", json!({"text": "hi"}), T).unwrap();
    assert!(!r.is_error);
    assert_eq!(r.structured, Some(json!({"text": "hi"})));
    assert_eq!(r.text(), r#"{"text":"hi"}"#);

    let r = c.call("fail", json!({}), T).unwrap();
    assert!(r.is_error);
    assert_eq!(r.text(), "failed on purpose");

    let r = c.call("echo", json!({}), T).unwrap();
    assert!(r.is_error, "missing required argument");

    match c.call("nope", json!({}), T) {
        Err(McpError::Rpc { code, message }) => {
            assert_eq!(code, -32602);
            assert!(message.contains("nope"));
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(c.request("resources/list", json!({}), T), Err(McpError::Rpc { code: -32601, .. })));
    assert_eq!(c.request("ping", json!({}), T).unwrap(), json!({}));
}

#[test]
fn paging_follows_the_cursor() {
    let mut c = server(&[("LITE_MCP_TEST_TOOLS", "7"), ("LITE_MCP_TEST_PAGE", "3")]);
    let tools = c.list_tools(T).unwrap();
    assert_eq!(tools.len(), 11);
    assert_eq!(tools[10].name, "extra_6");
}

#[test]
fn timeout_then_late_answer_is_skipped() {
    let mut c = server(&[]);
    let t0 = Instant::now();
    match c.call("sleep", json!({"ms": 600}), Duration::from_millis(100)) {
        Err(McpError::Timeout(m)) => assert_eq!(m, "tools/call"),
        other => panic!("{other:?}"),
    }
    assert!(t0.elapsed() < Duration::from_millis(500));
    // The late answer to the sleep comes first; the client skips it.
    let r = c.call("echo", json!({"text": "after"}), T).unwrap();
    assert_eq!(r.structured, Some(json!({"text": "after"})));
}

#[test]
fn stray_output_and_a_crash() {
    let mut c = server(&[("LITE_MCP_TEST_NOISE", "1")]);
    assert_eq!(c.call("echo", json!({"text": "x"}), T).unwrap().structured, Some(json!({"text": "x"})));
    assert!(matches!(c.call("exit", json!({}), T), Err(McpError::Closed)));
    std::thread::sleep(Duration::from_millis(50));
    assert!(!c.is_alive());
}

#[test]
fn shutdown_ends_the_process() {
    let c = server(&[]);
    let pid = c.pid();
    let t0 = Instant::now();
    c.shutdown(Duration::from_secs(3));
    // Closing stdin is enough: no kill needed, so it is quick.
    assert!(t0.elapsed() < Duration::from_secs(1));
    assert!(!PathBuf::from(format!("/proc/{pid}")).exists() || std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| s.contains(") Z")));
}

#[test]
fn missing_program() {
    assert!(matches!(Client::spawn(&["/nonexistent/lite-x".into()], T), Err(McpError::Spawn(_))));
    // A program that is not an MCP server: it exits, the client sees it close.
    assert!(matches!(Client::spawn(&["true".into()], T), Err(McpError::Closed | McpError::Io(_))));
}

fn test_entry(dir: &std::path::Path) -> AppEntry {
    let apps = dir.join("applications");
    std::fs::create_dir_all(&apps).unwrap();
    std::fs::write(
        apps.join("lite-test.desktop"),
        format!("[Desktop Entry]\nType=Application\nName=Test\nComment=A test app\nExec={BIN}\nX-Lite-MCP=test-server\n"),
    )
    .unwrap();
    let mut found = catalog::discover_in(&[apps], &dir.join("cache"), "", &[]);
    assert_eq!(found.len(), 1);
    found.remove(0)
}

#[test]
fn catalog_caches_the_description() {
    let d = scratch("catalog");
    let e = test_entry(&d);
    assert_eq!(e.summary, "A test app");
    assert!(e.cached().is_none());
    let desc = e.describe(T).unwrap();
    assert_eq!(desc.tool_names(), ["echo", "sleep", "fail", "exit"]);
    assert_eq!(desc.instructions(), "A test server.");
    assert!(desc.full_chars() > 100);
    // Now from disk, without a server.
    let cached = e.cached().unwrap();
    assert_eq!(cached, desc);
    let file: serde_json::Value = serde_json::from_slice(&std::fs::read(&e.cache_file).unwrap()).unwrap();
    assert_eq!(file["app"]["summary"], "A test app");
    assert_eq!(file["key"]["path"], BIN);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn pool_starts_lazily_and_reaps() {
    let d = scratch("pool");
    let e = test_entry(&d);
    let mut pool = Pool::new(vec![e.clone()]).with_idle(Duration::from_millis(200));
    assert!(pool.running().is_empty());
    assert!(pool.next_reap().is_none());
    let r = pool.call("lite-test", "echo", json!({"text": "a"})).unwrap();
    assert_eq!(r.structured, Some(json!({"text": "a"})));
    assert_eq!(pool.running(), ["lite-test"]);
    assert!(e.cached().is_some(), "the first start fills a missing cache");
    assert_eq!(pool.reap(), 0, "not idle yet");
    std::thread::sleep(Duration::from_millis(250));
    assert!(pool.next_reap().unwrap() <= Instant::now());
    assert_eq!(pool.reap(), 1);
    assert!(pool.running().is_empty());
    // A crash: the next call starts it again.
    assert!(pool.call("lite-test", "exit", json!({})).is_err());
    assert!(pool.running().is_empty());
    assert!(!pool.call("lite-test", "echo", json!({"text": "b"})).unwrap().is_error);
    assert!(matches!(pool.call("lite-nope", "echo", json!({})), Err(McpError::Protocol(_))));
    pool.stop_all();
    assert!(pool.running().is_empty());
    let _ = std::fs::remove_dir_all(&d);
}
