//! `lite-monitor --mcp`: live readings of this computer for AI clients, over MCP
//! on stdin and stdout (docs/mcp.md). Ported from LiteAura's monitor agent tools
//! (`plugins/monitor/src/tools`): same names, parameters and results.
//!
//! A reading is taken only inside a call (the first one waits for a short
//! baseline, as LiteAura's did); the sampler is kept between calls so rates
//! compare with the previous reading.
//!
//! `monitor_kill` differs: LiteAura parked the request and asked the user on
//! screen. An MCP client asks the user before a destructive tool, so here the
//! guard is checked and the signal sent at once; the window is then told to
//! read again.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use lite_mcp::{Args, ServerInfo, Tool, ToolError};
use lite_monitor_core::guard;
use lite_monitor_core::kill::{self, Sig};
use lite_monitor_core::procs::ProcInfo;
use lite_monitor_core::sampler::{self, Sampler, Snapshot, SortKey};
use serde_json::{json, Value};

use crate::APP;

const INSTRUCTIONS: &str = include_str!("../mcp/instructions.md");

const GB: f64 = 1024.0 * 1024.0 * 1024.0;
const MB: f64 = 1024.0 * 1024.0;

/// Serves until stdin closes; the process exit code.
pub fn run() -> i32 {
    let info = ServerInfo::new(APP, env!("CARGO_PKG_VERSION")).title("Monitor");
    match lite_mcp::serve_stdio(&info, INSTRUCTIONS.trim(), tools()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{APP}: mcp: {e}");
            1
        }
    }
}

pub fn tools() -> Vec<Tool> {
    let sampler = Rc::new(RefCell::new(Sampler::default()));
    let (s1, s2, s3) = (sampler.clone(), sampler.clone(), sampler);
    vec![
        Tool::new("monitor_status", move |a| status(&mut s1.borrow_mut(), a))
            .title("System status")
            .description("Live summary: CPU, memory and swap, GPUs, temperatures, fans, battery, top processes, local AI processes, and findings (plain observations).")
            .aliases(&["system_status", "system_monitor"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "detail": { "type": "string", "enum": ["temps", "disks", "network", "all"], "description": "Adds every sensor and core, disk space and I/O, or network rates." }
                }
            }))
            .read_only(),
        Tool::new("monitor_processes", move |a| processes(&mut s2.borrow_mut(), a))
            .title("Processes")
            .description("The top processes, sorted. cpu_pct is a share of one core; vram_mb, gpu_pct, local_ai and cannot_end appear when they apply.")
            .aliases(&["list_processes", "top_processes"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "sort": { "type": "string", "enum": ["cpu", "mem", "gpu", "name", "pid", "user"], "default": "cpu" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 10 },
                    "query": { "type": "string", "description": "Filter by name, command, user or pid." }
                }
            }))
            .read_only(),
        Tool::new("monitor_kill", move |a| end(&mut s3.borrow_mut(), a))
            .title("End a process")
            .description("End one of the user's processes by pid or name. Lite's shell, the session, system and other users' processes are refused.")
            .aliases(&["kill_process", "end_process"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "pid": { "type": "integer", "minimum": 1 },
                    "name": { "type": "string" },
                    "signal": { "type": "string", "enum": ["term", "kill"], "default": "term", "description": "term asks it to quit; kill forces it, only when term did not work." }
                }
            }))
            .destructive(),
    ]
}

fn r1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn gb(v: u64) -> f64 {
    (v as f64 / GB * 100.0).round() / 100.0
}

fn human_bytes(b: u64) -> String {
    if b as f64 >= GB {
        format!("{:.1} GB", b as f64 / GB)
    } else {
        format!("{:.0} MB", b as f64 / MB)
    }
}

/// A compact process row for the model.
fn proc_json(p: &ProcInfo) -> Value {
    let mut v = json!({
        "pid": p.pid,
        "name": p.name,
        "user": p.user,
        "cpu_pct": p.cpu,
        "mem_mb": (p.mem as f64 / MB).round(),
        "mem_pct": r1(p.mem_pct),
    });
    if let Some(k) = p.ai {
        v["local_ai"] = json!(k);
    }
    if let Some(m) = p.gpu_mem {
        v["vram_mb"] = json!((m as f64 / MB).round());
    }
    if let Some(b) = p.gpu_busy {
        v["gpu_pct"] = json!(r1(b));
    }
    if let Some(r) = p.protected {
        v["cannot_end"] = json!(r);
    }
    if p.cmd.len() > p.name.len() {
        let mut cmd = p.cmd.clone();
        if cmd.len() > 120 {
            let mut cut = 120;
            while !cmd.is_char_boundary(cut) {
                cut -= 1;
            }
            cmd.truncate(cut);
            cmd.push_str("...");
        }
        v["cmd"] = json!(cmd);
    }
    v
}

/// Plain observations the model can lead with.
pub fn findings(s: &Snapshot) -> Vec<String> {
    let mut out = Vec::new();
    if s.cpu.usage >= 85.0 {
        out.push(format!("CPU is busy: {:.0}% overall", s.cpu.usage));
    }
    if let Some(t) = s.temp("cpu") {
        if t >= 90.0 {
            out.push(format!("CPU is very hot ({t:.0} C): it is probably throttling"));
        } else if t >= 80.0 {
            out.push(format!("CPU is hot ({t:.0} C)"));
        }
    }
    if let Some(t) = s.temp("gpu") {
        if t >= 85.0 {
            out.push(format!("GPU is hot ({t:.0} C)"));
        }
    }
    if s.memory.percent() >= 90.0 {
        out.push(format!("Memory is nearly full ({:.0}%)", s.memory.percent()));
    }
    if s.memory.swap_total > 0 && s.memory.swap_percent() >= 30.0 {
        out.push(format!("Swap in use ({:.0}%): the system may be paging to disk", s.memory.swap_percent()));
    }
    if let (Some(max), Some(cur)) = (s.cpu.max_mhz, s.cpu.mhz) {
        if s.cpu.usage > 50.0 && cur < max * 0.5 {
            out.push(format!("CPU clock is low under load ({cur:.0} of {max:.0} MHz): thermal or power throttling"));
        }
    }
    for g in &s.gpus {
        if g.busy.unwrap_or(0.0) >= 80.0 {
            out.push(format!("{} is busy ({:.0}%)", g.name, g.busy.unwrap_or(0.0)));
        }
    }
    for p in sampler::heavy_gpu(&s.processes).iter().filter(|p| p.ai.is_some()).take(3) {
        out.push(format!(
            "Local AI process running: {} (pid {}, {})",
            p.name,
            p.pid,
            match p.gpu_mem {
                Some(m) => format!("{} of video memory", human_bytes(m)),
                None => format!("{} of RAM", human_bytes(p.mem)),
            }
        ));
    }
    for m in &s.mounts {
        if m.total > 0 && m.used as f64 / m.total as f64 >= 0.95 {
            out.push(format!("Disk {} is almost full", m.mount));
        }
    }
    for b in &s.batteries {
        if b.status == "Discharging" && b.percent <= 15.0 {
            out.push(format!("Battery low ({:.0}%)", b.percent));
        }
    }
    if let Some(max) = s.fans.iter().map(|f| f.rpm).filter(|r| *r > 0).max() {
        if max >= 5000 {
            out.push(format!("Fans are loud ({max} rpm)"));
        }
    }
    out
}

pub fn status_json(s: &Snapshot, detail: &str) -> Value {
    let busiest: Vec<Value> = {
        let mut c: Vec<(usize, f64)> = s.cpu.cores.iter().map(|c| c.usage).enumerate().collect();
        c.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        c.into_iter().take(4).map(|(i, u)| json!({ "core": i, "pct": r1(u) })).collect()
    };
    let hottest = s
        .temps
        .iter()
        .max_by(|a, b| a.celsius.partial_cmp(&b.celsius).unwrap_or(std::cmp::Ordering::Equal))
        .map(|t| json!({ "sensor": t.label, "chip": t.chip, "c": r1(t.celsius) }));
    let mut v = json!({
        "cpu": {
            "model": s.cpu.model,
            "usage_pct": r1(s.cpu.usage),
            "cores": s.cpu.cores.len(),
            "busiest_cores": busiest,
            "mhz": s.cpu.mhz.map(|m| m.round()),
            "max_mhz": s.cpu.max_mhz.map(|m| m.round()),
            "load": s.cpu.load,
        },
        "memory": {
            "total_gb": gb(s.memory.total),
            "used_gb": gb(s.memory.used),
            "used_pct": r1(s.memory.percent()),
            "swap_total_gb": gb(s.memory.swap_total),
            "swap_used_gb": gb(s.memory.swap_used),
        },
        "temps_c": {
            "cpu": s.temp("cpu").map(r1),
            "gpu": s.temp("gpu").map(r1),
            "storage": s.temp("storage").map(r1),
            "battery": s.temp("battery").map(r1),
            "hottest": hottest,
        },
        "fans_rpm": s.fans.iter().map(|f| json!({ "fan": f.label, "rpm": f.rpm })).collect::<Vec<_>>(),
        "gpus": s.gpus.iter().map(|g| json!({
            "name": g.name,
            "driver": g.driver,
            "busy_pct": g.busy.map(r1),
            "vram_used_gb": g.vram_used.map(gb),
            "vram_total_gb": g.vram_total.map(gb),
            "temp_c": g.temp.map(r1),
            "power_w": g.power_w.map(r1),
        })).collect::<Vec<_>>(),
        "battery": s.batteries.first().map(|b| json!({
            "pct": b.percent, "status": b.status, "watts": b.watts.map(r1),
            "minutes_left": b.minutes_left.map(|m| m.round()), "health_pct": b.health.map(|h| h.round()),
        })),
        "uptime_h": r1(s.cpu.uptime / 3600.0),
        "processes": s.processes.len(),
        "top_cpu": sampler::select(&s.processes, "", SortKey::Cpu, 5).iter().map(proc_json).collect::<Vec<_>>(),
        "top_memory": sampler::select(&s.processes, "", SortKey::Mem, 5).iter().map(proc_json).collect::<Vec<_>>(),
        "gpu_heavy_or_local_ai": sampler::heavy_gpu(&s.processes).iter().take(8).map(proc_json).collect::<Vec<_>>(),
        "findings": findings(s),
        "note": "cpu_pct of a process is a share of one core (a process on four cores can show 400).",
    });
    let all = detail == "all";
    if all || detail == "temps" {
        v["all_temps"] = json!(s.temps.iter().map(|t| json!({ "chip": t.chip, "sensor": t.label, "kind": t.category, "c": r1(t.celsius) })).collect::<Vec<_>>());
        v["all_cores"] = json!(s.cpu.cores.iter().map(|c| json!({ "pct": r1(c.usage), "mhz": c.mhz.map(|m| m.round()) })).collect::<Vec<_>>());
    }
    if all || detail == "disks" {
        v["disks"] = json!({
            "mounts": s.mounts.iter().map(|m| json!({ "mount": m.mount, "fs": m.fs, "total_gb": gb(m.total), "used_gb": gb(m.used), "free_gb": gb(m.free) })).collect::<Vec<_>>(),
            "io": s.disks.iter().map(|d| json!({ "disk": d.name, "read_mb_s": r1(d.rx / MB), "write_mb_s": r1(d.tx / MB) })).collect::<Vec<_>>(),
        });
    }
    if all || detail == "network" {
        v["network"] = json!(s.net.iter().filter(|n| n.up.unwrap_or(false) || n.rx > 0.0 || n.tx > 0.0).map(|n| json!({ "iface": n.name, "down_kb_s": r1(n.rx / 1024.0), "up_kb_s": r1(n.tx / 1024.0) })).collect::<Vec<_>>());
    }
    v
}

/// A full reading (it waits for the baseline on the first call).
fn snapshot(s: &mut Sampler) -> Arc<Snapshot> {
    s.refresh()
}

fn status(s: &mut Sampler, a: &Value) -> Result<Value, ToolError> {
    let detail = a.param_str("detail").unwrap_or_default();
    Ok(status_json(&snapshot(s), &detail))
}

fn processes(s: &mut Sampler, a: &Value) -> Result<Value, ToolError> {
    let sort = SortKey::parse(&a.param_str("sort").unwrap_or_default());
    let limit = a.param_u32("limit").unwrap_or(10).clamp(1, 100) as usize;
    let query = a.param_str("query").unwrap_or_default();
    let snap = snapshot(s);
    let list = sampler::select(&snap.processes, &query, sort, limit);
    Ok(json!({
        "total": snap.processes.len(),
        "cpu_count": snap.cpu.cores.len(),
        "processes": list.iter().map(proc_json).collect::<Vec<_>>(),
    }))
}

/// The processes a name points at: exact names first, then partial ones;
/// of a family (a browser's helpers) only the topmost.
pub fn resolve_name<'a>(procs: &'a [ProcInfo], name: &str) -> Vec<&'a ProcInfo> {
    let n = name.trim().to_lowercase();
    if n.is_empty() {
        return Vec::new();
    }
    // A zombie has already ended: there is nothing left to end.
    let live = || procs.iter().filter(|p| !p.state.to_lowercase().starts_with('z'));
    let mut hits: Vec<&ProcInfo> = live().filter(|p| p.name.to_lowercase() == n).collect();
    if hits.is_empty() {
        hits = live().filter(|p| p.name.to_lowercase().contains(&n)).collect();
    }
    let pids: std::collections::HashSet<i32> = hits.iter().map(|p| p.pid).collect();
    hits.into_iter().filter(|p| !pids.contains(&p.ppid)).collect()
}

fn end(s: &mut Sampler, a: &Value) -> Result<Value, ToolError> {
    let Some(sig) = Sig::parse(a.param_str("signal").as_deref()) else {
        return Err(ToolError::new("signal must be \"term\" or \"kill\""));
    };
    let pid = match (a.param_u32("pid"), a.param_str("name")) {
        (Some(pid), _) => pid as i32,
        (None, Some(name)) => {
            let snap = snapshot(s);
            let hits = resolve_name(&snap.processes, &name);
            match hits.len() {
                0 => return Err(ToolError::new(format!("no process is called {name}"))),
                1 => hits[0].pid,
                _ => {
                    let list: Vec<Value> = hits.iter().take(10).map(|p| proc_json(p)).collect();
                    return Ok(json!({
                        "ambiguous": true,
                        "candidates": list,
                        "note": "Several processes match: ask the user which one (or call again with its pid).",
                    }));
                }
            }
        }
        (None, None) => return Err(ToolError::new("give a pid or a name")),
    };
    // The guard runs again inside `signal`, right before the signal.
    let c = kill::signal(pid, None, sig, None).map_err(|code| ToolError::new(format!("pid {pid} cannot be ended: {}", guard::explain(code))))?;
    lite_core::bus::send(APP, "refresh");
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
    Ok(json!({
        "ended": true,
        "pid": c.pid,
        "name": c.name,
        "user": c.user,
        "mem_mb": (c.mem as f64 / MB).round(),
        "signal": sig.as_str(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: i32, ppid: i32, name: &str) -> ProcInfo {
        ProcInfo {
            pid,
            ppid,
            name: name.into(),
            cmd: name.into(),
            user: "eev".into(),
            uid: 1000,
            state: "running".into(),
            cpu: 0.0,
            mem: 0,
            mem_pct: 0.0,
            threads: 1,
            start: 1,
            ai: None,
            gpu_mem: None,
            gpu_busy: None,
            protected: None,
            session: 0,
            exe: None,
            cpu_ticks: 0,
        }
    }

    #[test]
    fn names_resolve_to_the_family_head() {
        let list = vec![p(10, 1, "firefox"), p(11, 10, "firefox"), p(12, 1, "firefox-bin-helper"), p(20, 1, "bash")];
        let hits = resolve_name(&list, "Firefox");
        assert_eq!(hits.iter().map(|p| p.pid).collect::<Vec<_>>(), vec![10]);
        assert_eq!(resolve_name(&list, "helper").len(), 1);
        assert!(resolve_name(&list, "nothing").is_empty());
    }
}
