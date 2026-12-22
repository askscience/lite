//! `lite-monitor --mcp` through its real stdio server. The only processes ended
//! are copies of this test program, started under a name of their own.

use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use lite_mcp::testing::{Sandbox, TIMEOUT};
use serde_json::json;

const BIN: &str = env!("CARGO_BIN_EXE_lite-monitor");
/// Longer than the sampler's `MIN_INTERVAL`: the next reading is a new one.
const FRESH: Duration = Duration::from_millis(900);

/// This program copied under a name no other process has (`lmcp<test pid><tag>`);
/// run as [`sleeper_body`] it only sleeps. Not a copy of `sleep`: where that is
/// one program for every command (uutils, busybox), another name makes it quit.
fn sleeper(sb: &Sandbox, tag: &str) -> (PathBuf, String) {
    let name = format!("lmcp{}{tag}", std::process::id());
    let path = sb.root.join(&name);
    std::fs::copy(std::env::current_exe().unwrap(), &path).unwrap();
    (path, name)
}

fn start(path: &PathBuf) -> Child {
    Command::new(path).args(["--exact", "sleeper_body", "--ignored"]).stdout(Stdio::null()).spawn().unwrap()
}

#[test]
#[ignore = "the body of the processes the other tests end"]
fn sleeper_body() {
    std::thread::sleep(Duration::from_secs(60));
}

/// Waits for `child` to end; the signal that ended it.
fn ended_by(child: &mut Child) -> Option<i32> {
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(5) {
        if let Some(st) = child.try_wait().unwrap() {
            return st.signal();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    None
}

#[test]
fn tools_are_listed_with_schemas() {
    let sb = Sandbox::new("monitor-list");
    let t0 = Instant::now();
    let mut c = sb.start(BIN);
    assert!(t0.elapsed() < Duration::from_secs(2));
    assert_eq!(c.server_info()["name"], "lite-monitor");
    assert!(c.instructions().contains("monitor_status"));
    let tools = c.list_tools(TIMEOUT).unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["monitor_status", "monitor_processes", "monitor_kill"]);
    assert!(tools[0].read_only() && tools[1].read_only());
    assert!(tools[2].destructive() && !tools[2].open_world());
    assert_eq!(tools[2].input_schema["properties"]["signal"]["enum"], json!(["term", "kill"]));
}

#[test]
fn status_and_processes() {
    let sb = Sandbox::new("monitor-read");
    let mut c = sb.start(BIN);
    let s = sb.ok(&mut c, "monitor_status", json!({}));
    assert!(s["memory"]["total_gb"].as_f64().unwrap() > 0.0);
    assert!(s["cpu"]["cores"].as_u64().unwrap() >= 1);
    assert!(s["top_cpu"].is_array() && s["findings"].is_array());
    assert!(s["processes"].as_u64().unwrap() > 1);
    assert!(s.get("disks").is_none());
    let all = sb.ok(&mut c, "system_status", json!({"detail": "all"}));
    assert!(all.get("disks").is_some() && all.get("network").is_some() && all.get("all_temps").is_some() && all.get("all_cores").is_some());
    assert!(sb.err(&mut c, "monitor_status", json!({"detail": "everything"})).contains("detail"));

    let (path, name) = sleeper(&sb, "p");
    let mut child = start(&path);
    // Readings closer than 0.8 s share the last one (as in LiteAura).
    std::thread::sleep(FRESH);
    let p = sb.ok(&mut c, "monitor_processes", json!({"query": name}));
    assert_eq!(p["processes"].as_array().unwrap().len(), 1);
    let row = &p["processes"][0];
    assert_eq!(row["pid"], child.id());
    assert_eq!(row["name"], name);
    assert!(row["mem_mb"].is_number() && row.get("cannot_end").is_none());
    assert!(p["total"].as_u64().unwrap() > 1 && p["cpu_count"].as_u64().unwrap() >= 1);
    let by_mem = sb.ok(&mut c, "monitor_processes", json!({"sort": "mem", "limit": 3}));
    let mems: Vec<f64> = by_mem["processes"].as_array().unwrap().iter().map(|r| r["mem_mb"].as_f64().unwrap()).collect();
    assert_eq!(mems.len(), 3);
    assert!(mems.windows(2).all(|w| w[0] >= w[1]), "{mems:?}");
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn kill_by_pid_and_by_name() {
    let sb = Sandbox::new("monitor-kill");
    let window = sb.listen("lite-monitor");
    let widgets = sb.listen("lite-monitor-widgets");
    let mut c = sb.start(BIN);
    let (path, name) = sleeper(&sb, "k");

    let mut one = start(&path);
    let r = sb.ok(&mut c, "monitor_kill", json!({"pid": one.id()}));
    assert_eq!(r["ended"], true);
    assert_eq!(r["pid"], one.id());
    assert_eq!(r["signal"], "term");
    assert_eq!(r["name"], name);
    assert_eq!(ended_by(&mut one), Some(libc_sigterm()));
    assert_eq!(window.messages(), ["refresh"]);
    assert_eq!(widgets.messages(), ["refresh"]);

    // Two with the same name: nothing ends, the candidates come back.
    let (mut a, mut b) = (start(&path), start(&path));
    std::thread::sleep(Duration::from_millis(100));
    let r = sb.ok(&mut c, "monitor_kill", json!({"name": name}));
    assert_eq!(r["ambiguous"], true);
    assert_eq!(r["candidates"].as_array().unwrap().len(), 2);
    assert!(a.try_wait().unwrap().is_none() && b.try_wait().unwrap().is_none());
    assert!(window.messages().is_empty());
    let _ = b.kill();
    let _ = b.wait();
    std::thread::sleep(FRESH);
    let r = sb.ok(&mut c, "end_process", json!({"name": name, "signal": "kill"}));
    assert_eq!((r["pid"].as_u64(), r["signal"].as_str()), (Some(a.id() as u64), Some("kill")));
    assert_eq!(ended_by(&mut a), Some(9));
    assert_eq!(window.messages(), ["refresh"]);

    // Refused or wrong.
    assert!(sb.err(&mut c, "monitor_kill", json!({"pid": 1})).contains("cannot be ended"));
    assert!(sb.err(&mut c, "monitor_kill", json!({"pid": 999_999_999})).contains("already exited"));
    assert!(sb.err(&mut c, "monitor_kill", json!({})).contains("give a pid or a name"));
    assert!(sb.err(&mut c, "monitor_kill", json!({"name": format!("{name}-none")})).contains("no process"));
    assert!(sb.err(&mut c, "monitor_kill", json!({"pid": 5, "signal": "hup"})).contains("signal"));
    assert!(window.messages().is_empty());
}

fn libc_sigterm() -> i32 {
    15
}
