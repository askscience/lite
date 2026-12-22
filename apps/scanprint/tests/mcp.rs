//! `lite-scanprint --mcp` through its real stdio server, in a private home,
//! with the simulators on localhost in place of every printer and scanner.

use lite_mcp::testing::{Sandbox, TIMEOUT};
use lite_scanprint_core::{sim::Sim, testpage};
use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_lite-scanprint");

/// The servers started here inherit these: no CUPS, no SANE, no network.
fn only_simulated(sim: &Sim) {
    std::env::set_var("LITE_MDNS_ADDR", sim.mdns.to_string());
    std::env::set_var("LITE_CUPS_SOCKET", "/nonexistent/cups.sock");
    std::env::set_var("LITE_SCANIMAGE", "/nonexistent/scanimage");
}

#[test]
fn tools_ask_and_never_print_or_scan() {
    let sim = Sim::start(&["application/pdf"]);
    only_simulated(&sim);
    let sb = Sandbox::new("scanprint");
    let win = sb.listen("lite-scanprint");
    let mut c = sb.start(BIN);
    assert_eq!(c.server_info()["name"], "lite-scanprint");
    let tools = c.list_tools(TIMEOUT).unwrap();
    let mut names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["print_file", "print_jobs", "printers_list", "scan_document"]);
    for t in &tools {
        assert_eq!(t.destructive(), ["print_file", "scan_document"].contains(&t.name.as_str()), "{}", t.name);
    }

    // No printer yet.
    assert_eq!(sb.ok(&mut c, "printers_list", json!({}))["printers"], json!([]));
    std::fs::create_dir_all(sb.home().join("Documents")).unwrap();
    std::fs::write(sb.home().join("Documents/a.pdf"), testpage::pdf("Sim", "")).unwrap();
    std::fs::write(sb.home().join("Documents/a.odt"), [0u8, 1, 2]).unwrap();
    assert!(sb.err(&mut c, "print_file", json!({ "path": "Documents/a.pdf" })).contains("no printer"));

    // One added, as the window writes it.
    let data = sb.data_dir("scanprint");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("printers.json"), json!({ "printers": [{ "id": "Desk", "uri": sim.printer(), "name": "Desk printer" }] }).to_string()).unwrap();
    let list = sb.ok(&mut c, "printers_list", json!({}));
    assert_eq!((&list["printers"][0]["label"], &list["printers"][0]["state"], &list["printers"][0]["ink"][1]["level_pct"]), (&json!("Desk printer"), &json!("ready"), &json!(18)));

    let p = sb.ok(&mut c, "print_file", json!({ "path": "Documents/a.pdf", "printer": "desk", "copies": 2, "two_sided": true }));
    assert_eq!((&p["pending"], &p["printer"], &p["copies"]), (&json!(true), &json!("Desk"), &json!(2)));
    sb.err(&mut c, "print_file", json!({ "path": "/etc/hostname" }));
    sb.err(&mut c, "print_file", json!({ "path": "Documents/a.odt" }));
    sb.err(&mut c, "print_file", json!({ "path": "Documents/a.pdf", "pages": "x" }));
    sb.err(&mut c, "print_file", json!({ "path": "Documents/a.pdf", "printer": "garage" }));

    let s = sb.ok(&mut c, "scan_document", json!({ "mode": "bw", "name": "Letter" }));
    assert_eq!((&s["pending"], &s["scanner"]), (&json!(true), &json!("Lite Simulator MFP")));
    assert_eq!(sb.ok(&mut c, "print_jobs", json!({})), json!({ "active": [], "finished": [] }));

    // Both went to the window as questions, and nothing reached the devices.
    let msgs = win.messages();
    let of = |k: &str| msgs.iter().find_map(|m| m.strip_prefix(k)).map(|j| serde_json::from_str::<Value>(j).unwrap()).unwrap_or_default();
    assert_eq!(of("ask-print ")["printer"], "Desk");
    assert_eq!((&of("ask-scan ")["mode"], &of("ask-scan ")["name"]), (&json!("lineart"), &json!("Letter")));
    let seen = sim.state.lock().unwrap();
    assert!(seen.printed.is_empty() && seen.scans == 0);
}
