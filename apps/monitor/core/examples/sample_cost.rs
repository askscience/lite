//! Times the sampler's parts on this machine: `sample_cost [rounds]`.
use std::time::Instant;

fn main() {
    let n: u32 = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(10);
    let mut s = lite_monitor_core::sampler::Sampler::default();
    let _ = s.read(lite_monitor_core::sampler::Scope::ALL);
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let mut total = 0.0;
    for _ in 0..n {
        let t = Instant::now();
        let _ = s.read(lite_monitor_core::sampler::Scope::ALL);
        total += t.elapsed().as_secs_f64() * 1e3;
        std::thread::sleep(std::time::Duration::from_millis(1000));
    }
    println!("read(ALL): {:.2} ms average", total / n as f64);
    let t = Instant::now();
    for _ in 0..n {
        let _ = lite_monitor_core::procs::scan(1 << 30);
    }
    println!("procs::scan: {:.2} ms", t.elapsed().as_secs_f64() * 1e3 / n as f64);
    let mut sc = lite_monitor_core::procs::Scanner::default();
    let _ = sc.scan(1 << 30);
    let t = Instant::now();
    for _ in 0..n {
        let _ = sc.scan(1 << 30);
    }
    println!("Scanner::scan (warm): {:.2} ms", t.elapsed().as_secs_f64() * 1e3 / n as f64);
    let t = Instant::now();
    for _ in 0..n {
        let _ = lite_monitor_core::sys::read_core_mhz(2);
    }
    println!("read_core_mhz: {:.2} ms", t.elapsed().as_secs_f64() * 1e3 / n as f64);
    let t = Instant::now();
    for _ in 0..n {
        let _ = lite_monitor_core::sys::read_mounts();
    }
    println!("read_mounts: {:.2} ms", t.elapsed().as_secs_f64() * 1e3 / n as f64);
    let t = Instant::now();
    for _ in 0..n {
        let _ = lite_monitor_core::sys::read_batteries();
    }
    println!("read_batteries: {:.2} ms", t.elapsed().as_secs_f64() * 1e3 / n as f64);

    macro_rules! time {
        ($label:expr, $e:expr) => {{
            let t = Instant::now();
            for _ in 0..n {
                let _ = $e;
            }
            println!("{}: {:.2} ms", $label, t.elapsed().as_secs_f64() * 1e3 / n as f64);
        }};
    }
    use lite_monitor_core::{guard, sys};
    time!("diskstats", sys::read_diskstats());
    time!("net_dev", sys::read_net_dev());
    time!("max_mhz", sys::read_max_mhz());
    time!("live_ctx", guard::live_ctx(None));
    let mut sensors = sys::Sensors::default();
    time!("sensors", sensors.read());
    time!("meminfo", sys::parse_meminfo(&sys::read("/proc/meminfo").unwrap_or_default()));
    time!("stat", sys::parse_proc_stat(&sys::read("/proc/stat").unwrap_or_default()));
}
