//! lite-sync-idle MODE SECONDS [RELAY]
//!
//! Binds an endpoint, lets it settle for ten seconds, then prints what it used while
//! nothing happened. Modes: `runtime` (no endpoint), `local` (no relay), `relay` (the
//! relay given), `public` (iroh's own relays, no address lookup).
use std::time::{Duration, Instant};

use iroh::endpoint::{presets, NetReportConfig, PortmapperConfig};
use iroh::{Endpoint, RelayMode};
use iroh_relay::{tls::CaTlsConfig, RelayConfig, RelayMap, RelayQuicConfig};

fn field(text: &str, key: &str) -> u64 {
    text.lines().find_map(|l| l.strip_prefix(key)).and_then(|r| r.trim_start_matches(':').split_whitespace().next()?.parse().ok()).unwrap_or(0)
}

/// CPU time in ms, and how often any thread went to sleep and woke.
fn used() -> (f64, u64, usize) {
    let mut switches = 0;
    let mut ns = 0u64;
    let mut threads = 0;
    for t in std::fs::read_dir("/proc/self/task").unwrap().flatten() {
        threads += 1;
        switches += field(&std::fs::read_to_string(t.path().join("status")).unwrap_or_default(), "voluntary_ctxt_switches");
        ns += std::fs::read_to_string(t.path().join("schedstat")).ok().and_then(|s| s.split(' ').next()?.parse::<u64>().ok()).unwrap_or(0);
    }
    (ns as f64 / 1e6, switches, threads)
}

fn memory(when: &str) {
    let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let m = std::fs::read_to_string("/proc/self/smaps_rollup").unwrap_or_default();
    println!("{when}: rss {} kB, pss {} kB, private dirty {} kB, peak {} kB", field(&s, "VmRSS"), field(&m, "Pss"), field(&m, "Private_Dirty"), field(&s, "VmHWM"));
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).map(String::as_str).unwrap_or("local").to_string();
    let secs: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(120);
    memory("start");
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let t = Instant::now();
        let ep = match mode.as_str() {
            "runtime" => None,
            _ => {
                let relay = match mode.as_str() {
                    "relay" => RelayMode::Custom(RelayMap::from(RelayConfig::new(args[3].parse().expect("relay url"), args.get(4).and_then(|p| p.parse().ok()).map(RelayQuicConfig::new)))),
                    "public" => RelayMode::Default,
                    _ => RelayMode::Disabled,
                };
                let mut b = Endpoint::builder(presets::Minimal);
                if mode == "relay" {
                    b = b.ca_tls_config(CaTlsConfig::insecure_skip_verify());
                }
                let ep = b
                    .alpns(vec![b"lite/idle/0".to_vec()])
                    .relay_mode(relay)
                    .portmapper_config(PortmapperConfig::Disabled)
                    .net_report_config(if mode == "public" || mode == "relay" { NetReportConfig::default() } else { NetReportConfig::minimal() })
                    .bind()
                    .await
                    .expect("bind");
                println!("bound in {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
                Some(ep)
            }
        };
        // A second endpoint in the same process, and a connection held open to it.
        let mut held = Vec::new();
        if let (Some(ep), "pair") = (&ep, mode.as_str()) {
            let other = Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled).portmapper_config(PortmapperConfig::Disabled).bind().await.expect("bind");
            let port = ep.bound_sockets().iter().find(|a| a.is_ipv4()).expect("a port").port();
            let to = iroh::EndpointAddr::new(ep.id()).with_ip_addr(([127, 0, 0, 1], port).into());
            let (a, b) = tokio::join!(other.connect(to, b"lite/idle/0"), async { ep.accept().await.expect("open").await });
            held.push((a.expect("connect"), b.expect("accept"), other));
        }
        if let Some(ep) = ep.as_ref().filter(|_| mode != "local" && mode != "pair") {
            let online = tokio::time::timeout(Duration::from_secs(15), ep.online()).await.is_ok();
            println!("relay connected: {online}, {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
        }
        tokio::time::sleep(Duration::from_secs(10)).await;
        memory("settled");
        let a = used();
        println!("cpu so far {:.1} ms, {} threads", a.0, a.2);
        let from = Instant::now();
        tokio::time::sleep(Duration::from_secs(secs)).await;
        let b = used();
        let s = from.elapsed().as_secs_f64();
        println!("idle {s:.0} s: cpu {:.2} ms ({:.4} %), {:.1} wakeups a minute", b.0 - a.0, (b.0 - a.0) / s / 10.0, (b.1 - a.1) as f64 * 60.0 / s);
        memory("end");
        if let Some(ep) = ep {
            ep.close().await;
        }
    });
}
