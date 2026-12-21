//! `lite-terminal --mcp` through its real stdio server, in a private home.

use lite_mcp::testing::{Sandbox, TIMEOUT};
use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_lite-terminal");

#[test]
fn lists_liteauras_tools() {
    let sb = Sandbox::new("terminal");
    let mut c = sb.start(BIN);
    assert_eq!(c.server_info()["name"], "lite-terminal");
    let tools = c.list_tools(TIMEOUT).unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["terminal_appearance", "terminal_exec", "terminal_find", "terminal_pane"]);
}

#[test]
fn exec_runs_in_a_persistent_shell_and_is_approved() {
    let sb = Sandbox::new("terminal-exec");
    let mut c = sb.start(BIN);
    // Only terminal_exec asks the user first.
    let tools = c.list_tools(TIMEOUT).unwrap();
    let json_of = |name: &str| -> Value { tools.iter().find(|t| t.name == name).unwrap().annotations.clone() };
    assert!(json_of("terminal_exec").get("destructiveHint").is_none());
    assert_eq!(json_of("terminal_find")["destructiveHint"], false);

    let r = sb.ok(&mut c, "terminal_exec", json!({"command": "echo lite-$((6*7))"}));
    assert_eq!(r["command"], "echo lite-$((6*7))");
    assert!(r["output"].as_str().unwrap().contains("lite-42"), "{r}");
    assert_eq!(r["timed_out"], false);
    // cd carries over, and is remembered for the next server.
    sb.ok(&mut c, "terminal_exec", json!({"cmd": "cd /usr"}));
    let r = sb.ok(&mut c, "terminal_exec", json!({"command": "pwd"}));
    assert!(r["output"].as_str().unwrap().contains("/usr"), "{r}");
    assert_eq!(std::fs::read_to_string(sb.data_dir("terminal").join("agent-cwd")).unwrap().trim(), "/usr");
    // The guard refuses before anything runs.
    assert!(sb.err(&mut c, "terminal_exec", json!({"command": "rm -rf /"})).contains("Blocked"));
    assert!(sb.err(&mut c, "terminal_exec", json!({"command": "  "})).contains("No command"));
}

#[test]
fn view_tools_drive_the_window() {
    let sb = Sandbox::new("terminal-view");
    let mut c = sb.start(BIN);
    // No window: the tools say so.
    assert!(sb.err(&mut c, "terminal_find", json!({"query": "x"})).contains("not open"));
    let window = sb.listen("lite-terminal");
    let r = sb.ok(&mut c, "terminal_find", json!({"query": "error", "regex": true}));
    assert_eq!(r, json!({"query": "error", "backwards": false, "regex": true, "case_sensitive": false}));
    assert_eq!(window.messages(), [format!("find {r}")]);
    let r = sb.ok(&mut c, "terminal_pane", json!({"action": "split right"}));
    assert_eq!(r["action"], "split_right");
    assert_eq!(window.messages(), ["pane {\"action\":\"split_right\"}"]);
    assert!(sb.err(&mut c, "terminal_pane", json!({"action": "explode"})).contains("split_right"));
}

#[test]
fn appearance_is_remembered() {
    let sb = Sandbox::new("terminal-look");
    let window = sb.listen("lite-terminal");
    let mut c = sb.start(BIN);
    let r = sb.ok(&mut c, "terminal_appearance", json!({}));
    assert_eq!((r["font_size"].as_i64(), r["palette"].as_str()), (Some(13), Some("theme")));
    assert!(window.messages().is_empty());
    let r = sb.ok(&mut c, "terminal_appearance", json!({"font_size": "in", "palette": "Solarized Dark"}));
    assert_eq!((r["font_size"].as_i64(), r["palette"].as_str()), (Some(14), Some("solarized-dark")));
    assert_eq!(window.messages(), ["refresh"]);
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(sb.data_dir("terminal").join("settings.json")).unwrap()).unwrap();
    assert_eq!(saved["font_size"], 14);
    assert_eq!(sb.ok(&mut c, "terminal_appearance", json!({"font_size": 99}))["font_size"], 32);
    assert!(sb.err(&mut c, "terminal_appearance", json!({"palette": "neon"})).contains("unknown palette"));
}
