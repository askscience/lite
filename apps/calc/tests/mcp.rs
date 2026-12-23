//! `lite-calc --mcp` through its real stdio server, in a private home.
//! Set up by scripts/port-plugin.py: add a test per tool as it is ported.

use lite_mcp::testing::{Sandbox, TIMEOUT};

const BIN: &str = env!("CARGO_BIN_EXE_lite-calc");

#[test]
fn lists_liteauras_tools() {
    let sb = Sandbox::new("calc");
    let mut c = sb.start(BIN);
    assert_eq!(c.server_info()["name"], "lite-calc");
    let tools = c.list_tools(TIMEOUT).unwrap();
    let mut names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["calc_chart", "calc_clear", "calc_create", "calc_delete", "calc_export", "calc_filter", "calc_format", "calc_freeze", "calc_import", "calc_list", "calc_read", "calc_sheets", "calc_sort", "calc_write"]);
}

#[test]
fn a_budget_from_start_to_export() {
    use serde_json::json;
    let sb = Sandbox::new("calc-edit");
    let mut c = sb.start(BIN);
    let v = sb.ok(&mut c, "calc_create", json!({ "title": "Budget", "cells": { "A1": "Item", "B1": "Cost", "A2": "Rent", "B2": 700, "A3": "Food", "B3": "250.5", "B4": "=SUM(B2:B3)" } }));
    let id = v["sheet_id"].as_str().unwrap().to_string();
    assert!(id.ends_with("Documents/Budget.ods"));
    assert_eq!(sb.ok(&mut c, "calc_read", json!({}))["values"]["B4"], 950.5);
    sb.ok(&mut c, "calc_write", json!({ "cells": { "B3": "300" } }));
    sb.ok(&mut c, "calc_format", json!({ "range": "A1:B1", "bold": true, "fill": "#ffeeaa" }));
    sb.ok(&mut c, "calc_sort", json!({ "range": "A1:B3", "by": "B", "header": true }));
    let r = sb.ok(&mut c, "calc_read", json!({ "sheet_id": "Budget" }));
    assert_eq!((r["cells"]["A2"].as_str(), r["values"]["B4"].as_f64(), r["formats"]["A1"]["b"].as_bool()), (Some("Food"), Some(1000.0), Some(true)));
    let f = sb.ok(&mut c, "calc_filter", json!({ "range": "A1:B3", "column": "B", "condition": ">500" }));
    assert_eq!(f["hidden_rows"], 1);
    sb.ok(&mut c, "calc_chart", json!({ "range": "A1:B3", "type": "pie", "title": "Costs" }));
    let l = sb.ok(&mut c, "calc_chart", json!({ "action": "list" }));
    let u = sb.ok(&mut c, "calc_chart", json!({ "action": "update", "chart_id": l["charts"][0]["id"], "title": "All costs" }));
    assert_eq!(u["charts"][0]["title"], "All costs");
    sb.ok(&mut c, "calc_freeze", json!({ "rows": 1 }));
    sb.ok(&mut c, "calc_sheets", json!({ "action": "add", "name": "Notes" }));
    sb.ok(&mut c, "calc_write", json!({ "cells": { "Notes!A1": "=Sheet1!B4*2" } }));
    let r = sb.ok(&mut c, "calc_read", json!({ "sheet": "Notes" }));
    assert_eq!(r["values"]["A1"], 2000.0);
    sb.err(&mut c, "calc_sheets", json!({ "action": "delete", "sheet": "Sheet1" }));
    let e = sb.ok(&mut c, "calc_export", json!({ "format": "xlsx" }));
    // The .xlsx opens as a spreadsheet of its own.
    let x = sb.ok(&mut c, "calc_read", json!({ "sheet_id": e["path"], "sheet": 1 }));
    assert_eq!((x["charts"].as_array().map(Vec::len), x["freeze"]["rows"].as_u64()), (Some(1), Some(1)));
    // A .csv cannot keep a formula: refused, unless told.
    let home = sb.home();
    std::fs::write(home.join("t.csv"), "a,b\n1,2\n").unwrap();
    sb.ok(&mut c, "calc_import", json!({ "path": "t.csv" }));
    sb.err(&mut c, "calc_write", json!({ "sheet_id": "t", "cells": { "C2": "=A2+B2" } }));
    sb.ok(&mut c, "calc_write", json!({ "sheet_id": "t", "cells": { "C2": "=A2+B2" }, "allow_loss": true }));
    assert_eq!(std::fs::read_to_string(home.join("t.csv")).unwrap(), "a,b,\n1,2,3\n");
    sb.err(&mut c, "calc_delete", json!({ "sheet_id": id }));
    sb.ok(&mut c, "calc_delete", json!({ "sheet_id": id, "confirm": true }));
    assert!(!std::path::Path::new(&id).exists());
}
