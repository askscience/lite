//! `lite-calculator --mcp` through its real stdio server, in a private home.

use lite_mcp::testing::Sandbox;
use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_lite-calculator");

fn history_file(sb: &Sandbox) -> Value {
    serde_json::from_slice(&std::fs::read(sb.data_dir("calculator").join("history.json")).unwrap()).unwrap()
}

#[test]
fn tools_are_listed_with_schemas() {
    let sb = Sandbox::new("calculator-list");
    let mut c = sb.start(BIN);
    assert_eq!(c.server_info()["name"], "lite-calculator");
    assert!(c.instructions().contains("calculator_eval"));
    let tools = c.list_tools(lite_mcp::testing::TIMEOUT).unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["calculator_eval", "calculator_history", "calculator_clear_history"]);
    assert_eq!(tools[0].input_schema["required"], json!(["expression"]));
    assert!(tools[1].read_only());
    assert!(tools[2].destructive());
    assert!(!tools[0].destructive());
}

#[test]
fn eval_history_and_clear() {
    let sb = Sandbox::new("calculator-tools");
    let window = sb.listen("lite-calculator");
    let mut c = sb.start(BIN);

    let r = sb.ok(&mut c, "calculator_eval", json!({"expression": " (2+3)*4 "}));
    assert_eq!(r, json!({"expression": "(2+3)*4", "result": 20.0, "result_text": "20"}));
    assert_eq!(window.messages(), ["refresh"]);
    // LiteAura's alias for the tool still answers.
    let r = sb.ok(&mut c, "calculate", json!({"expression": "50+10%"}));
    assert_eq!(r["result_text"], "55");
    assert!(sb.err(&mut c, "calculator_eval", json!({"expression": "  "})).contains("expression required"));
    assert!(sb.err(&mut c, "calculator_eval", json!({"expression": "2+"})).len() > 0);

    // What the window reads: newest first, with the time.
    let file = history_file(&sb);
    assert_eq!(file[0]["expression"], "50+10%");
    assert_eq!(file[0]["result"], "55");
    assert_eq!(file[1]["result"], "20");
    assert_eq!(file[0]["at"].as_str().unwrap().len(), 19);

    let h = sb.ok(&mut c, "calculator_history", json!({"limit": 1}));
    assert_eq!(h["count"], 1);
    assert_eq!(h["history"][0]["expression"], "50+10%");
    assert_eq!(h["history"][0]["at"], file[0]["at"]);
    assert_eq!(sb.ok(&mut c, "calculator_history", json!({}))["count"], 2);

    window.messages();
    assert_eq!(sb.ok(&mut c, "calculator_clear_history", json!({})), json!({"cleared": true}));
    assert_eq!(window.messages(), ["refresh"]);
    assert_eq!(history_file(&sb), json!([]));
    assert_eq!(sb.ok(&mut c, "calculator_history", json!({}))["count"], 0);
}
